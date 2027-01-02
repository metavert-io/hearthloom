// messages.js — what agents told you (Agents → Messages, and a tab on each agent's page), and how each
// is asked to communicate. The server decides what this viewer may see and names every moment (core
// store/agent_log.rs). A line sent on to a messaging channel says what became of it (channels.js).
import { loadError } from "/assets/supervision.js";
import { vaultEpoch, watchVault } from "/assets/configuration.js";
import { esc, linked, marked, plain, report } from "/assets/words.js";

const MOMENTS = [["finished", "Finished"], ["didnt_finish", "Didn't finish"], ["needs_you", "Needs you"],
  ["started", "Started"], ["note", "Note"]];
const TAG = { finished: "tag-ok", didnt_finish: "tag-bad", needs_you: "tag-now" };
const SHOWN = 240;
const oneLine = (s) => String(s || "").replace(/\s+/g, " ").trim();

/// What became of it in each channel; being kept here goes without saying.
const went = (m) => (m.delivery || []).filter((d) => d.label).map((d) =>
  `<p class="meta log-went${d.state === "failed" ? " is-failed" : ""}">${esc(d.label)}${d.why ? `: ${marked(d.why)}` : ""}</p>`).join("");

/// One message. `agent` false on that agent's own page; `asked` is what its task was asked, on that
/// task's page: there it stands above this with its report and its actions that wait for an OK.
export function logRow(m, when = (t) => t, agent = true, asked = null) {
  const inTask = asked != null;
  const about = inTask && oneLine(asked).startsWith(oneLine(m.about).replace(/…$/, "")) ? "" : m.about;
  const ended = m.moment === "finished" || m.moment === "didnt_finish";
  const text = inTask && ended ? "" : m.text || "";
  const long = [...text].length > SHOWN + 60 || text.split("\n").length > 4;
  const first = (words) => [...words].slice(0, SHOWN).join("") + "…";
  const start = ended ? plain(first(text)) : marked(first(oneLine(text)));
  // what it wants to do is no link, as on the card that asks (agents.js)
  const whole = ended ? `<div class="md">${report(text)}</div>`
    : `<div>${m.moment === "needs_you" ? marked(text) : linked(text)}</div>`;
  const open = m.moment === "needs_you" && m.waiting;
  const task = m.task && !inTask && `#/agents/${encodeURIComponent(m.agent.id)}/tasks/${encodeURIComponent(m.task)}`;
  return `<article class="log-line" data-log="${esc(m.id)}">
    <p class="log-head"><span class="zone-tag ${m.moment === "needs_you" && !open ? "" : TAG[m.moment] || ""}">${esc(m.label)}</span>
      ${agent ? `<a href="#/agents/${encodeURIComponent(m.agent.id)}/messages">${esc(m.agent.name)}</a>` : ""}
      <time class="meta" datetime="${esc(m.at)}">${esc(when(m.at))}</time></p>
    ${about ? `<p class="log-about">${linked(about)}</p>` : ""}
    ${!text ? "" : long ? `<details class="log-text"><summary>${start} <span class="log-more">Show all</span></summary>${whole}</details>`
      : `<div class="log-text">${whole}</div>`}
    ${m.hidden ? `<p class="agent-hidden">⚠ ${m.hidden} hidden character${m.hidden === 1 ? "" : "s"}, shown as ⟦U+…⟧</p>` : ""}
    ${task ? `<a class="section-link" href="${task}">${m.report ? "Whole report" : "Open the task"}</a>` : ""}
    ${m.message ? `<button class="linkish log-whole" data-message="${esc(m.message)}">Whole message</button>` : ""}
    ${m.moment !== "needs_you" ? "" : !open ? `<span class="meta">No longer waiting</span>`
      : inTask && !about ? "" : `<a class="section-link" href="#/agents/decisions">Decide</a>`}
    ${m.only_open ? `<p class="meta">${esc(m.only_open)}</p>` : ""}
    ${went(m)}
  </article>`;
}

/// The list with its filters; `wireLog` fills it. `agent` names one (its own page), else `agents` can be
/// chosen from.
export function logSection(agent, agents = []) {
  const pick = (cls, name, all, options) => `<select class="${cls}" aria-label="${name}"><option value="">${all}</option>${
    options.map(([v, label]) => `<option value="${esc(v)}">${esc(label)}</option>`).join("")}</select>`;
  return `<section class="agent-log" data-log-of="${esc(agent || "")}">
    <div class="log-filters">${agent ? "" : pick("log-agent", "Agent", "All agents", agents.map((a) => [a.id, a.name]))}
      ${pick("log-moment", "Moment", "All messages", MOMENTS)}
      ${agent ? "" : `<a class="section-link" href="#/integrations/slack">Get these in Slack</a>`}</div>
    <div class="log-lines" aria-live="polite"><p class="meta">Loading…</p></div>
    <button class="btn btn-quiet log-earlier" hidden>Earlier messages</button></section>`;
}

const chosen = {};

/// Put the whole of a message that was cut short in its place.
async function whole(button, api) {
  const line = button.closest(".log-line");
  button.disabled = true;
  try {
    const { message } = await api(`/v1/agents/messages/${encodeURIComponent(button.dataset.message)}`);
    line.querySelector(".log-text").outerHTML = `<div class="log-text"><div>${linked(message.body)}</div></div>`;
    button.remove();
  } catch (err) {
    button.disabled = false;
    button.textContent = `Couldn't load it: ${err.message}. Try again`;
  }
}

export function wireLog(body, { api, when }) {
  body.querySelectorAll("[data-log-of]").forEach((el) => {
    const agent = el.dataset.logOf;
    const kept = chosen[agent] ||= { agent: "", moment: "" };
    const lines = el.querySelector(".log-lines");
    const earlier = el.querySelector(".log-earlier");
    const who = el.querySelector(".log-agent");
    const moment = el.querySelector(".log-moment");
    if (who) { who.value = kept.agent; if (who.value !== kept.agent) who.value = kept.agent = ""; }
    moment.value = kept.moment;
    let turn = 0;
    const fill = async (offset = 0) => {
      const mine = ++turn;
      const query = new URLSearchParams({ limit: "30", offset: String(offset) });
      if (agent || kept.agent) query.set("agent", agent || kept.agent);
      if (kept.moment) query.set("moment", kept.moment);
      earlier.disabled = true;
      try {
        const page = await api(`/v1/agents/log?${query}`);
        if (mine !== turn) return;
        const rows = page.messages.map((m) => logRow(m, when, !agent)).join("");
        if (offset) lines.insertAdjacentHTML("beforeend", rows);
        else lines.innerHTML = rows || `<p class="meta">${kept.moment || kept.agent ? "No messages like this."
          : `No messages yet. You'll see here when ${agent ? "it" : "an agent"} finishes, can't finish or needs you.`}</p>`;
        if (page.stopped) lines.insertAdjacentHTML("beforeend", `<p class="meta">Older messages weren't looked through. Choose an agent, or unlock the vault.</p>`);
        lines.querySelectorAll(".log-whole").forEach((b) => { b.onclick = () => whole(b, api); });
        earlier.hidden = page.next_offset == null;
        earlier.onclick = () => fill(page.next_offset);
      } catch (err) {
        if (mine !== turn) return;
        const failed = `<p class="meta" role="alert">Couldn't load the messages: ${esc(err.message)} <button class="linkish log-again">Try again</button></p>`;
        if (offset) lines.insertAdjacentHTML("beforeend", failed); else lines.innerHTML = failed;
        lines.querySelectorAll(".log-again").forEach((b) => { b.onclick = () => { b.closest("p").remove(); fill(offset); }; });
      }
      earlier.disabled = false;
    };
    if (who) who.onchange = () => { kept.agent = who.value; fill(); };
    moment.onchange = () => { kept.moment = moment.value; fill(); };
    fill();
  });
}

/// The newest message, for an agent's card.
export function newestLine(id, m) {
  return m ? `<dt>Message</dt><dd class="log-newest"><a href="#/agents/${encodeURIComponent(id)}/messages">${esc(m.label)}${m.line ? `: ${esc(m.line)}` : ""}</a></dd>` : "";
}

const DETAIL = { short: "Short", normal: "Normal", full: "Everything" };

/// The choices in one line; the server sends the names of the moments with them.
function commsLine(comms) {
  const on = comms.choices.moments.filter((m) => comms.moments.includes(m.id)).map((m) => m.label.toLowerCase());
  return `${DETAIL[comms.detail]} detail · ${on.join(", ") || "only its own notes"}${comms.note ? " · your note" : ""}`;
}

/// The note on style from before Memory: shown only while it has words, and gone once saved empty.
function noteRow(comms, id) {
  const memory = `<a href="#/agents/${encodeURIComponent(id)}/memory">Memory</a>`;
  if (!comms.note) return `<p class="meta comms-note">How should it write? Tell it in ${memory}.</p>`;
  return `<div class="comms-row comms-note"><label><span>An earlier note</span>
      <textarea class="comms-text" rows="3" maxlength="${Number(comms.choices.note_chars)}">${esc(comms.note)}</textarea></label>
      <p class="meta">To tell it more, use ${memory}.</p></div>`;
}

/// HOW AN AGENT COMMUNICATES: its owner's choices. `app`: a connected app, which has no Memory to tell.
export function commsSection(comms, id, app = false) {
  if (!comms) return "";
  const c = comms.choices;
  return `<details class="agent-comms" data-comms-of="${esc(id)}"><summary>How it communicates
      <span class="meta comms-sum">${esc(commsLine(comms))}</span></summary>
    <label class="comms-row"><span>Detail</span><select class="comms-detail">${c.detail.map((d) =>
      `<option value="${esc(d)}" ${d === comms.detail ? "selected" : ""}>${esc(DETAIL[d] || d)}</option>`).join("")}</select></label>
    <fieldset class="comms-row"><legend>Tell me when it</legend>${c.moments.map((m) =>
      `<label><input type="checkbox" class="comms-moment" value="${esc(m.id)}" ${comms.moments.includes(m.id) ? "checked" : ""}> ${esc(m.label.toLowerCase())}</label>`).join("")}</fieldset>
    ${app ? "" : noteRow(comms, id)}
    <button class="btn comms-save">Save</button>
    <p class="meta">It shapes how reports are written, never what the agent may do.</p>
    <p class="meta comms-said" role="status" hidden></p></details>`;
}

export function wireComms(body, { apiPost }) {
  body.querySelectorAll("[data-comms-of]").forEach((el) => {
    const button = el.querySelector(".comms-save");
    const said = el.querySelector(".comms-said");
    button.onclick = async () => {
      button.disabled = true;
      const note = el.querySelector(".comms-text");
      try {
        const saved = await apiPost("/v1/agents/comms", { id: el.dataset.commsOf, comms: {
          detail: el.querySelector(".comms-detail").value,
          moments: [...el.querySelectorAll(".comms-moment:checked")].map((b) => b.value),
          ...(note ? { note: note.value } : {}),
        } });
        said.textContent = "Saved. It follows this from its next run.";
        said.hidden = false;
        el.querySelector(".comms-sum").textContent = commsLine(saved.comms);
        if (note && !saved.comms.note) el.querySelector(".comms-note").outerHTML = noteRow(saved.comms, el.dataset.commsOf);
      } catch (err) { said.textContent = err.message; said.hidden = false; }
      button.disabled = false;
    };
  });
}

/* ————— the channel that is one agent's own ————— */

/// Where an agent's messages go in each channel you paired, and the private one that can be its own: you
/// write there and it answers (daemon channels/ask/persona.rs). `wirePlaces` fills it; with no channel
/// paired there is nothing to say.
export const placeSection = (id) => `<section class="agent-places" data-places-of="${esc(id)}"></section>`;

/// Its own place; your direct messages are no agent's.
const ownPlace = (c, agent) => [c.places?.[agent]].find((p) => p && !p.dm);
/// A channel without its tokens counts while it still has a place to send to: it was paired.
const isPaired = ({ channel: c }) => Boolean(c && c.status !== "connected" && c.place?.id);

/// What is so now, in a line. Why it isn't the one who answers in its place is the server's to say (`why`).
function placeSays(entry, agent) {
  const c = entry.channel;
  const name = esc(entry.name);
  const own = ownPlace(c, agent);
  const settings = (does) => `<a href="#/integrations/${encodeURIComponent(entry.id)}">${does}</a>`;
  const stopped = c.status === "paused" ? `${name} is paused` : c.status === "no_tokens" ? `${name} ${settings("needs its tokens again")}` : "";
  const sends = c.senders === "all" || c.senders.only.includes(agent);
  if (!own) {
    const to = c.places?.[agent]?.dm || c.place.dm ? "your direct messages" : `<b>${esc(c.place.name)}</b>`;
    return `No ${name} channel of its own${stopped ? `. ${stopped}, so nothing is sent` : sends ? `: its messages go to ${to}` : ": its messages stay in Hearthloom"}.`;
  }
  const answers = stopped ? `${stopped}, so nothing is sent or answered there.`
    : !c.answers.on ? `It doesn't answer there until you ${settings("turn answers on")}.`
      : esc(c.places[agent].why || c.answers.cant || "Write there and it answers you.");
  return `Its ${name} channel: <b>${esc(own.name)}</b>. ${answers}${stopped || sends ? "" : ` Its own messages stay in Hearthloom: ${settings("you left it out")}.`}`;
}

/// The private channels to choose from: its own, and those the provider shows (`found`).
function placeChoices(c, agent, found = []) {
  const own = ownPlace(c, agent);
  const known = new Map([own, ...found].filter(Boolean).map((p) => [p.id, p.name]));
  const shared = (id) => id === c.place.id || Object.entries(c.places || {}).some(([of, p]) => of !== agent && p.id === id);
  return `<option value="">None of its own</option>${[...known].map(([id, name]) =>
    `<option value="${esc(id)}" ${id === own?.id ? "selected" : ""}>${esc(name)}${shared(id) ? " (others write there too)" : ""}</option>`).join("")}`;
}

/// `changing`: the channel whose form is open.
export function placeRows(view, agent, changing = "") {
  const rows = view.channels.filter(isPaired).map((entry) => {
    const c = entry.channel;
    const open = entry.id === changing;
    const way = open ? "" : !c.mine ? `<span class="meta">Change it on ${esc(c.host.name)}.</span>`
      : !view.vault_open ? `<span class="meta">Unlock your vault to change it.</span>`
        : `<button class="linkish" data-do="change" data-channel="${esc(entry.id)}">${ownPlace(c, agent) ? "Change" : "Choose one"}</button>`;
    return `<p>${placeSays(entry, agent)} ${way}</p>${!open ? "" : `<form>
      <label>${esc(entry.name)} channel <select>${placeChoices(c, agent)}</select></label>
      <p class="meta">${esc(entry.setup.place)} <button type="button" class="linkish" data-do="look">Look again</button></p>
      <div class="place-acts"><button class="btn">Save</button><button type="button" class="btn btn-quiet" data-do="cancel">Cancel</button></div></form>`}`;
  });
  return rows.length ? `${rows.join("")}<p class="meta place-said" role="status"></p>` : "";
}

export function wirePlaces(body, { api, apiPost }) {
  body.querySelectorAll("[data-places-of]").forEach((el) => {
    const agent = el.dataset.placesOf;
    let view = null;
    let changing = "";
    let turn = 0;
    const at = (selector) => el.querySelector(selector);
    const here = (epoch) => el.isConnected && epoch === vaultEpoch();
    const say = (text) => { const p = at(".place-said"); if (p) p.textContent = text.replace(/^./, (c) => c.toUpperCase()); };
    const show = (channel = "") => { changing = channel; turn++; el.innerHTML = placeRows(view, agent, changing); };
    const close = (said = "") => { show(); say(said); at('[data-do="change"]')?.focus(); };
    const path = (what) => `/v1/channels/${encodeURIComponent(changing)}/${what}`;

    /// What went wrong is said under the form, which keeps what was chosen. `work` gets whether the form is
    /// still there; what it returns is said, unless something else was begun meanwhile.
    const run = async (button, doing, work) => {
      const epoch = vaultEpoch();
      const mine = ++turn;
      const live = () => here(epoch) && button.isConnected;
      button.disabled = true;
      say(doing);
      const said = await work(live).catch((err) => err.message);
      if (!live()) return;
      button.disabled = false;
      if (mine === turn) say(said || "");
    };
    const look = () => run(at('[data-do="look"]'), "Looking…", async (live) => {
      const { places } = await api(path("places"));
      if (!live()) return "";
      const pick = at("select");
      const chosen = pick.value;
      pick.innerHTML = placeChoices(view.channels.find((e) => e.id === changing).channel, agent, places);
      pick.value = chosen;
      return places.length ? "" : "No private channel has Hearthloom in it yet.";
    });
    const save = () => {
      const place = at("select").value;
      if (place === (ownPlace(view.channels.find((e) => e.id === changing).channel, agent)?.id || "")) return close();
      return run(at("form .btn"), "Saving…", async (live) => {
        const answer = await apiPost(path("settings"), { places: { [agent]: place || null } });
        if (!live()) return;
        view = answer;
        close("Saved.");
      });
    };

    el.onclick = (event) => {
      const button = event.target.closest("[data-do]");
      if (!button) return undefined;
      if (button.dataset.do === "cancel") return close();
      if (button.dataset.do === "look") return look();
      show(button.dataset.channel);
      at("select").focus();
      return look();
    };
    el.onsubmit = (event) => { event.preventDefault(); return save(); };

    const load = async () => {
      const epoch = vaultEpoch();
      try {
        const answer = await api("/v1/channels");
        if (here(epoch)) { view = answer; show(); }
      } catch { if (here(epoch)) loadError(el, "its channel", load); }
    };
    // who may change it goes with the lock, and so does a form begun
    watchVault(el, () => { el.replaceChildren(); return load(); });
    return load();
  });
}
