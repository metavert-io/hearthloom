import { watchVault, vaultEpoch, region } from "/assets/configuration.js";
import { loadError } from "/assets/supervision.js";
// channels.js — your own messaging channels (Integrations → Slack): what your agents tell you, sent
// where you read messages. Three steps, one at a time: make the app, pair it with you, choose what it may
// show. Then, if you turn it on, what you ask there is answered. The server checks everything (daemon
// channels/). A token is sent once and never comes back.
import { changedSees, seesSwitches } from "/assets/sees.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const MEMORY = [
  ["all", "Everything but the vault", "Whole messages, as you see them in Hearthloom."],
  ["compartments", "Only what I choose", "Anything else arrives as one line and a link."],
  ["none", "No details", "Every message is one line and a link."],
];

const when = (t) => (t ? new Date(t).toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }) : "");
const locked = `<p class="meta">Unlock your vault to do this.</p>`;
const step = (n, title, body) => `<section class="chan-step"><h3>${n}. ${esc(title)}</h3>${body}</section>`;

function tokenForm(entry, action, takeOver = false) {
  return `<form class="chan-tokens" ${takeOver ? "data-take-over" : ""}>${entry.tokens.map((t) => `<label>${esc(t.label)}
      <input type="password" data-token="${esc(t.id)}" placeholder="${esc(t.starts)}…" autocomplete="off" spellcheck="false" required>
      <small>${esc(t.whence)}</small></label>`).join("")}
    <button class="btn">${esc(action)}</button></form>`;
}

function createStep(entry, open) {
  const s = entry.setup;
  return step(1, `Make your own ${entry.name} app`, `
    <p><a class="btn" href="${esc(s.link)}" target="_blank" rel="noopener noreferrer">${esc(s.link_label)} ↗</a></p>
    <ol>${s.steps.map((t) => `<li>${esc(t)}</li>`).join("")}</ol>
    <p class="meta">${esc(s.warning)}</p>
    ${open ? tokenForm(entry, "Connect") + `<p class="meta">The tokens are checked with ${esc(entry.name)}, then sealed on this node. They aren't shown again.</p>` : locked}`);
}

function pairStep(entry, open, code) {
  const p = entry.channel.pairing;
  const listening = p?.state === "listening";
  const why = p?.state === "expired" ? "That code ran out." : p?.state === "failed" ? `That didn't work: ${p.why}` : "";
  return step(2, "Pair it with you", listening && code ? `
      <p class="chan-code" aria-label="Pairing code">${esc(code.code)}</p>
      <p>${esc(code.how)}</p>
      <p class="meta" role="status">Waiting for it. The code works once, until ${esc(when(code.expires_at))}.</p>`
    : `${why ? `<p role="alert">${esc(why)}</p>` : listening ? `<p class="meta">A code is waiting to be used, but it is shown only once.</p>` : ""}
      <p>You send the bot a code, so it knows which person is you.</p>
      ${open ? `<button class="btn" data-do="pair">${p ? "Show a new code" : "Show the code"}</button>` : locked}`);
}

function comps(choices, chosen) {
  const box = (label, text) => `<label><input type="checkbox" class="chan-comp" value="${esc(label)}" ${chosen.includes(label) ? "checked" : ""}> ${esc(text)}</label>`;
  const group = (title, boxes) => (boxes.length ? `<fieldset class="chan-group"><legend>${title}</legend>${boxes.join("")}</fieldset>` : "");
  return group("Life areas", (choices?.areas || []).map((a) => box(`area:${a}`, a)))
    + group("Sources", (choices?.sources || []).map((s) => box(`source:${s}`, s)))
    + group("Projects", (choices?.projects || []).map((p) => box(`project:${p.name}`, p.name)));
}

/// The places to choose from: those held now, until the provider is asked.
function placeOptions(channel, chosen, found, own) {
  const known = new Map([["dm", "Direct message"]]);
  for (const p of [channel.place, ...Object.values(channel.places || {})]) if (p.id && !p.dm) known.set(p.id, p.name);
  for (const p of found || []) known.set(p.id, p.name);
  const head = own ? `<option value="">Same as above</option>` : "";
  return head + [...known].map(([id, name]) => `<option value="${esc(id)}" ${id === chosen ? "selected" : ""}>${esc(name)}</option>`).join("");
}

const placeId = (p) => (!p ? "" : p.dm ? "dm" : p.id);

function chooseForm(entry, view, found) {
  const c = entry.channel;
  const only = c.senders === "all" ? null : c.senders.only;
  const q = c.quiet;
  return `<form class="chan-choose">
    <fieldset><legend>What it may show</legend>${MEMORY.map(([v, name, says]) => `<label class="conn-choice">
      <input type="radio" class="conn-reach" name="chan-memory-${esc(entry.id)}" value="${v}" ${v === c.memory ? "checked" : ""}>
      <span><b>${name}</b><small>${says}</small></span></label>${v !== "compartments" ? "" : `
      <div class="chan-comps" ${c.memory === v ? "" : "hidden"}>${comps(view.choices, c.compartments || [])}</div>`}`).join("")}
      <p class="meta">Nothing from your vault is ever sent, not even that it's there.</p></fieldset>
    <label class="chan-row"><span>Where</span><select class="chan-place">${placeOptions(c, placeId(c.place), found)}</select></label>
    <p class="meta">${esc(entry.setup.place)} <button type="button" class="linkish" data-do="places">Look for private channels</button></p>
    <label class="chan-row"><span>Which agents</span><select class="chan-who"><option value="all">All of them</option>
      <option value="only" ${only ? "selected" : ""}>Only some</option></select></label>
    <details class="chan-agents" ${only ? "open" : ""}><summary>Give an agent its own channel, or leave it out</summary>${view.agents.map((a) => `<div class="chan-agent" data-agent="${esc(a.id)}">
      <label><input type="checkbox" class="chan-sends" ${!only || only.includes(a.id) ? "checked" : ""} ${only ? "" : "disabled"}> ${esc(a.name)}</label>
      <select class="chan-agent-place" aria-label="Where ${esc(a.name)}'s messages go">${placeOptions(c, placeId(c.places?.[a.id]), found, true)}</select></div>`).join("") || `<p class="meta">No agents yet.</p>`}</details>
    <div class="chan-row"><label><input type="checkbox" class="chan-quiet" ${q ? "checked" : ""}> Quiet hours</label>
      <span class="chan-hours" ${q ? `data-from="${esc(q.from)}" data-to="${esc(q.to)}" data-tz="${esc(q.tz)}"` : "hidden"}><input type="time" class="chan-from" aria-label="From" value="${esc(q?.from || "22:00")}"> to
      <input type="time" class="chan-to" aria-label="To" value="${esc(q?.to || "07:00")}">
      <span class="meta chan-zone">${q ? esc(zoneSays(q.tz)) : ""}</span></span></div>
    <button class="btn">Save</button></form>`;
}

const zoneSays = (tz) => `${String(tz).replace(/_/g, " ")} time`;

/// The zone the hours in the form are in: the one they were saved with, until they are changed. New ones are
/// in the zone of whoever types them.
export function zoneOf(form, here) {
  const { from, to, tz } = form.querySelector(".chan-hours").dataset;
  const same = form.querySelector(".chan-from").value === from && form.querySelector(".chan-to").value === to;
  return tz && same ? tz : here;
}

/// Whether what the owner asks there is answered, and what turning it on means.
function askSection(entry, view, ui) {
  const a = entry.channel.answers;
  const name = esc(entry.name);
  const none = entry.channel.memory === "none";
  const why = a.on || !(none || !view.vault_open) ? "" : none ? "Choose what it may show first." : "Unlock your vault to turn this on.";
  const more = !a.on ? "" : !view.vault_open ? "" : `<details class="chan-looks" ${ui.looks ? "open" : ""}><summary>What an answer can look up besides memories</summary>
      ${seesSwitches(a.kinds, Object.fromEntries(a.kinds.map((k) => [k.id, k.set])), `chan-${entry.id}`)}
      <button class="btn btn-quiet" data-do="looks">Save</button></details>`;
  return `<section class="chan-ask"><label><input type="checkbox" role="switch" class="chan-answers" ${a.on ? "checked" : ""} ${why ? "disabled" : ""}>
      <b>Answer me in ${name}</b></label>
    <p>Write to the bot or in its threads, and Ask answers. In an agent's own channel, that agent answers and keeps what you tell it. Ask it for work, and that waits for your OK in Hearthloom.</p>
    <p class="meta">Only you are answered, where no one else can read. An answer shows no more than you chose above, nothing from your vault. Questions go to your AI provider and stay in Ask's history for ${a.kept_days} days.</p>
    ${why ? `<p class="meta">${why}</p>` : ""}${a.on && a.cant ? `<p class="chan-problem" role="alert">${esc(a.cant)}</p>` : ""}${more}</section>`;
}

/// How it is going, in a line or two.
function standing(entry) {
  const c = entry.channel;
  if (c.problem && !c.problem.only) return `<p class="chan-problem" role="alert">Not sending: ${esc(c.problem.why)}</p>`;
  if (c.status === "paused") return `<p>Paused. New messages stay in Hearthloom and aren't sent later.${c.answers?.on ? " What you write there isn't answered." : ""}</p>`;
  const parts = [`To ${c.place.dm ? "your direct messages" : esc(c.place.name)}`];
  if (c.waiting) parts.push(`${c.waiting} waiting${c.quiet_until ? ` until ${esc(c.quiet_until)}` : ""}`);
  if (c.failed_today) parts.push(`<a href="#/agents/messages">${c.failed_today} not sent today</a>`);
  parts.push(c.last_sent ? `last sent ${esc(when(c.last_sent))}` : "nothing sent yet");
  return `<p>${parts.join(" · ")}</p>`
    + (c.problem ? `<p class="chan-problem" role="alert">Not sending to ${esc(c.problem.only)}: ${esc(c.problem.why)}</p>` : "");
}

const STATUS = { no_tokens: "Needs its tokens", connected: "Not paired yet", paused: "Paused", paired: "On" };

/// The tokens are refused: new ones, in place of the old.
function againStep(entry, view, ui) {
  if (!ui.again) return `<button class="btn" data-do="again">Connect again</button>`;
  if (!view.vault_open) return locked;
  return `${tokenForm(entry, "Connect again")}<p class="meta">With the same app, your pairing, places and settings stay. Another app or workspace is paired anew.</p>`;
}

/// One provider's card. `ui`: {open, code, found, said, take, again, more, looks} — what the page keeps between paints.
export function channelCard(entry, view, ui = {}) {
  const c = entry.channel;
  const tag = c ? `<span class="zone-tag ${c.problem ? "tag-bad" : c.status === "paired" ? "tag-ok" : ""}">${c.problem ? (c.problem.only ? "Partly on" : "Not sending") : STATUS[c.status]}</span>` : "";
  const said = `<p class="chan-said" role="status" ${ui.said ? "" : "hidden"}>${esc(ui.said || "")}</p>`;
  let body;
  if (!c) {
    body = `<p class="meta">What your agents tell you, sent to your own ${esc(entry.name)}, where only you read it.</p>`
      + (ui.open ? createStep(entry, view.vault_open) : `<button class="btn" data-do="open">Set up</button>`);
  } else if (!c.mine) {
    body = `<p>${esc(c.host.name)} sends to ${esc(c.workspace)}. Change it there.</p>
      <p class="meta">Last seen ${esc(when(c.host.last_seen) || "a while ago")}. While it's off, messages wait up to ${c.gives_up_after_hours} hours.</p>
      ${ui.take ? (view.vault_open ? tokenForm(entry, "Send from here instead", true) : locked)
        : `<button class="linkish" data-do="take">That node is gone: send from this one</button>`}`;
  } else {
    const end = `<div class="chan-end"><button class="linkish" data-do="unpair" ${c.status === "connected" || c.status === "no_tokens" ? "hidden" : ""}>Unpair…</button>
      <button class="linkish" data-do="disconnect">Disconnect…</button></div>`;
    const refused = c.problem?.tokens;
    const about = `<p class="meta">${esc(c.workspace)} · sent by this node (${esc(c.host.name)}). While it's off, messages wait up to ${c.gives_up_after_hours} hours.</p>`;
    if (c.status === "no_tokens") {
      body = `<p role="alert">This node no longer has the tokens. Enter them again.</p>${view.vault_open ? tokenForm(entry, "Connect") : locked}${end}`;
    } else if (c.status === "connected") {
      body = (refused ? standing(entry) + againStep(entry, view, ui) : pairStep(entry, view.vault_open, ui.code)) + end;
    } else {
      const choose = view.vault_open ? chooseForm(entry, view, ui.found) : locked;
      const first = !c.last_sent && c.memory === "none" && !ui.saved;
      body = standing(entry)
        + (refused ? againStep(entry, view, ui) : "")
        + `<div class="chan-acts" ${refused ? "hidden" : ""}>${c.status === "paused" ? `<button class="btn" data-do="resume">Resume</button>`
          : `<button class="btn" data-do="test">Send a test</button><button class="btn btn-quiet" data-do="pause">Pause</button>`}</div>`
        + (first ? step(3, "Choose what it may show", choose)
          : `<details class="chan-more" ${ui.more ? "open" : ""}><summary>What it shows, where and when <span class="meta">${esc(c.reads)}</span></summary>${choose}</details>`)
        + askSection(entry, view, ui)
        + about + end;
    }
  }
  return `<div class="card chan" data-channel="${esc(entry.id)}"><div class="chan-head"><b>${esc(entry.name)}</b>${tag}</div>${body}${said}</div>`;
}

/// What the form says, as the server takes it. `here`: this browser's time zone.
export function chosenIn(form, here) {
  const one = (s) => form.querySelector(s);
  const all = (s) => [...form.querySelectorAll(s)];
  const memory = one(".conn-reach:checked").value;
  const only = one(".chan-who").value === "only";
  const rows = all(".chan-agent");
  return {
    clearance: { memory, compartments: memory === "compartments" ? all(".chan-comp:checked").map((b) => b.value) : [] },
    place: one(".chan-place").value,
    senders: only ? rows.filter((r) => r.querySelector(".chan-sends").checked).map((r) => r.dataset.agent) : "all",
    places: Object.fromEntries(rows.map((r) => [r.dataset.agent, r.querySelector(".chan-agent-place").value || null])),
    quiet: one(".chan-quiet").checked ? { from: one(".chan-from").value, to: one(".chan-to").value, tz: zoneOf(form, here) } : null,
  };
}

const kept = {};

export async function paintChannels(host, { api, apiPost, confirmDanger }) {
  for (const id of Object.keys(kept)) delete kept[id];
  let view;
  try { view = await api("/v1/channels"); } catch (err) {
    loadError(host, "Slack", () => paintChannels(host, { api, apiPost, confirmDanger }));
    return;
  }
  const paint = (preserve = false) => {
    const drafts = preserve ? [...host.querySelectorAll(".chan-tokens, .chan-choose")].map((form) => ({
      id: form.closest("[data-channel]").dataset.channel, form,
    })) : [];
    host.innerHTML = view.channels.map((e) => channelCard(e, view, kept[e.id] ||= {})).join("");
    for (const { id, form } of drafts) {
      const fresh = [...host.querySelectorAll("[data-channel]")].find((c) => c.dataset.channel === id)?.querySelector(form.matches(".chan-tokens") ? ".chan-tokens" : ".chan-choose");
      if (!fresh) continue;
      for (const selector of [".chan-comps", ".chan-agents"]) {
        const target = form.querySelector(selector), updated = fresh.querySelector(selector);
        if (target && updated) target.innerHTML = updated.innerHTML;
      }
      fresh.replaceWith(form);
    }
    host.querySelectorAll("[data-channel]").forEach(wire);
  };
  const wire = (card) => {
    const id = card.dataset.channel;
    const ui = kept[id];
    const entry = view.channels.find((e) => e.id === id);
    const post = (what, body = {}) => apiPost(`/v1/channels/${encodeURIComponent(id)}/${what}`, body);
    const say = (text) => { ui.said = text; const p = card.querySelector(".chan-said"); p.textContent = text; p.hidden = !text; };
    // one thing at a time; what went wrong stays beside it, and so does what was typed
    const run = async (button, doing, work) => {
      button.disabled = true;
      say(doing);
      try { await work(); } catch (err) { say(err.message); button.disabled = false; }
    };
    const changed = (next, said = "") => { view = next; kept[id].said = said; paint(); };
    const watch = () => {
      clearTimeout(ui.timer);
      ui.timer = setTimeout(async () => {
        if (!host.isConnected || !ui.code) return;
        const next = await api("/v1/channels").catch(() => null);
        const c = next?.channels.find((e) => e.id === id)?.channel;
        if (!next || c?.pairing?.state === "listening") { watch(); return; }
        ui.code = null;
        changed(next, c?.status === "paired" ? "Paired with you." : "");
      }, 2000);
    };
    const acts = {
      open: () => { ui.open = true; paint(); },
      take: () => { ui.take = true; paint(); },
      again: () => { ui.again = true; paint(); },
      pair: (b) => run(b, "", async () => { ui.code = await post("pair"); changed(await api("/v1/channels")); }),
      places: (b) => run(b, "Looking…", async () => {
        const { places } = await api(`/v1/channels/${encodeURIComponent(id)}/places`);
        ui.found = places;
        // only the lists: what was chosen meanwhile stays
        card.querySelectorAll(".chan-place, .chan-agent-place").forEach((s) => {
          const now = s.value;
          s.innerHTML = placeOptions(entry.channel, now, places, s.matches(".chan-agent-place"));
          s.value = now;
        });
        say(places.length ? `Found ${places.length}: choose one under Where.` : "No private channel has the bot in it yet.");
        b.disabled = false;
      }),
      test: (b) => run(b, "Sending…", async () => {
        const said = await post("test").then(() => `Sent. Look in ${entry.name}.`, (err) => err.message);
        changed(await api("/v1/channels"), said);
      }),
      looks: (b) => {
        const sees = changedSees(card);
        if (!Object.keys(sees).length) { say("Nothing changed."); return; }
        run(b, "Saving…", async () => changed(await post("settings", { sees }), "Saved. It counts from the next question."));
      },
      pause: (b) => run(b, "", async () => changed(await post("pause"))),
      resume: (b) => run(b, "", async () => changed(await post("resume"), "On again. Only new messages are sent.")),
      unpair: async (b) => {
        if (await confirmDanger({ title: `Unpair ${entry.name}?`, action: "Unpair",
          body: "Nothing more is sent until you pair it again. What was sent stays there." })) run(b, "", async () => { ui.code = null; changed(await post("unpair")); });
      },
      disconnect: async (b) => {
        if (await confirmDanger({ title: `Disconnect ${entry.name}?`, action: "Disconnect",
          body: `The tokens are deleted from this node and nothing more is sent. The app stays in ${entry.name} until you delete it there.` })) {
          run(b, "", async () => { kept[id] = {}; changed(await post("disconnect")); });
        }
      },
    };
    card.querySelectorAll("[data-do]").forEach((b) => { b.onclick = () => acts[b.dataset.do](b); });
    const tokens = card.querySelector(".chan-tokens");
    if (tokens) tokens.onsubmit = (ev) => {
      ev.preventDefault();
      run(tokens.querySelector("button"), `Checking with ${entry.name}…`, async () => {
        const given = Object.fromEntries([...tokens.querySelectorAll("[data-token]")].map((i) => [i.dataset.token, i.value.trim()]));
        const next = await post("connect", { tokens: given, take_over: "takeOver" in tokens.dataset });
        kept[id] = {};
        changed(next, next.said || "");
      });
    };
    const form = card.querySelector(".chan-choose");
    if (form) {
      const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
      const fit = () => {
        form.querySelector(".chan-zone").textContent = zoneSays(zoneOf(form, here));
        const only = form.querySelector(".chan-who").value === "only";
        form.querySelector(".chan-comps").hidden = form.querySelector(".conn-reach:checked").value !== "compartments";
        form.querySelector(".chan-hours").hidden = !form.querySelector(".chan-quiet").checked;
        form.querySelectorAll(".chan-sends").forEach((b) => { b.disabled = !only; if (!only) b.checked = true; });
        if (only) form.querySelector(".chan-agents").open = true;
      };
      form.onchange = fit;
      form.onsubmit = (ev) => {
        ev.preventDefault();
        const chosen = chosenIn(form, here);
        if (chosen.clearance.memory === "compartments" && !chosen.clearance.compartments.length) { say("Tick at least one, or choose No details."); return; }
        run(form.querySelector("button.btn"), "Saving…", async () => {
          const next = await post("settings", chosen);
          ui.saved = true;
          changed(next, "Saved. It counts from the next message.");
        });
      };
    }
    const answers = card.querySelector(".chan-answers");
    if (answers) answers.onchange = () => {
      const on = answers.checked;
      answers.disabled = true;
      say("");
      post(on ? "answer-on" : "answer-off").then(
        (next) => changed(next, on ? `On. Ask the bot something in ${entry.name}.` : "Off. Nothing you write there is read."),
        (err) => { say(err.message); answers.checked = !on; answers.disabled = false; });
    };
    const looks = card.querySelector(".chan-looks");
    if (looks) looks.ontoggle = () => { ui.looks = looks.open; };
    const more = card.querySelector(".chan-more");
    if (more) more.ontoggle = () => { ui.more = more.open; };
    if (ui.code) watch();
  };
  watchVault(host, (status) => {
    if (status.locked) {
      view.vault_open = false; view.choices = {}; view.agents = [];
      for (const e of view.channels) if (e.channel) { e.channel.reads = "Unlock to see access"; e.channel.compartments = []; }
      host.querySelectorAll(".chan-comps, .chan-agents, .chan-more summary .meta").forEach((el) => el.replaceChildren());
    }
    const notice = document.createElement("div"); host.prepend(notice);
    region(notice, "Slack access", async () => {
      const epoch = vaultEpoch();
      const fresh = await api("/v1/channels");
      if (epoch !== vaultEpoch() || !host.isConnected) return;
      view = fresh;
      if (status.locked) { notice.textContent = "Unlock the vault to change access."; return; }
      paint(true);
    });
  });
  paint();
}
