import { watchVault, vaultEpoch, region } from "/assets/configuration.js";
// connections.js — Integrations → Apps using Hearthloom: chat apps and agents
// (ChatGPT, Claude, Claude Code, Codex, any MCP client) connected to
// Hearthloom as agents it never runs. Each calls in with its own key, which
// reaches only Hearthloom's MCP endpoint and reads what its clearance allows
// — never the vault. ChatGPT (and Claude on the web, by default) signs in
// with OAuth instead: it gets an OAuth client (an id and a secret) that
// stands for that key, and each sign-in asks for your yes. Connecting one
// (or replacing its key) needs the vault open; revoking needs only you. A
// key or a client secret is shown once, here.
//
// Talks to /v1/agents/connections*; the server enforces all of it.

import { anySees, changedSees, endsItsKey, seesSection, seesSwitches, setSees, wireSees } from "/assets/sees.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// each preset said in one plain sentence (an ordinary clearance, and the switches it starts with)
export const REACH = {
  everything_but_health: ["Everything but the vault and your health", "Your work, personal and family life."],
  all: ["Everything but the vault", "Your health too."],
  compartments: ["Only what I choose", "Only the life areas, sources and Projects you tick."],
  none: ["No memories", "Only what you switch on. With nothing on, it gets no key yet."],
};

const CLIENT_HINT = {
  chatgpt: "ChatGPT signs in with OAuth (it can't send a key): you paste a client ID and secret into ChatGPT, "
    + "then press Allow on Hearthloom's sign-in page.",
  claude: "Claude on the web, the desktop app and your phone: OAuth like ChatGPT where this node has a public "
    + "https address, or the URL and a key.",
  claude_code: "Claude Code: one command, with the key read from an environment variable.",
  codex: "Codex: a few lines in ~/.codex/config.toml, the key read from an environment variable.",
  other: "Any MCP client that can send an Authorization header — or sign in with OAuth, given its return address.",
};

const state = { open: false, made: null };

const when = (t) => (t ? String(t).replace("T", " ").slice(0, 16) : "never");

const reachChoice = (key, now, scope) => `<label class="meta conn-choice">
    <input type="radio" name="conn-reach-${esc(scope)}" class="conn-reach" value="${key}" ${key === now ? "checked" : ""}>
    <span><b>${esc(REACH[key][0])}</b>${key === "everything_but_health" && !scope ? ` <span class="task-tag plain-tag">suggested</span>` : ""} — ${esc(REACH[key][1])}</span></label>`;

function row(c, choices) {
  const status = c.revoked ? "revoked" : c.stopped ? "stopped" : "on";
  const oauth = c.sign_in === "oauth";
  const client = (c.oauth_clients || [])[0];
  return `
  <div class="card" data-connection="${esc(c.id)}">
    <div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <b>${esc(c.name)}</b><span class="meta">${esc(c.client_label)}</span>
      <span class="task-tag plain-tag">${esc(status)}</span>
      <span class="meta">Ask ${c.ask ? "on" : "off"}${c.ask && c.asks_per_day ? ` (${esc(c.asks_per_day)} a day)` : ""}
        · ${c.may_propose ? "may propose memories and work" : "reads only"}
        · signs in with ${oauth ? `OAuth${client ? ` (client ${esc(client.client_id)})` : ""}` : "its key"}
        · last used ${esc(when(c.last_used_at))}</span>
      ${c.revoked ? "" : `<button class="btn btn-quiet conn-revoke">revoke…</button>`}
      <button class="btn btn-quiet conn-key">${c.revoked ? "give it a new key" : "replace its key"}</button>
      ${oauth && !c.revoked ? `<button class="btn btn-quiet conn-new-client">new client secret…</button>` : ""}
    </div>
    ${c.role ? `<p class="meta">${esc(c.role)}</p>` : ""}
    ${seesSection(c.sees, c.id)}
    <details class="conn-memory"><summary>Choose which memories it can read</summary>
      ${["everything_but_health", "all", "compartments", "none"].map((key) => reachChoice(key, c.reach, c.id)).join("")}
      <div class="conn-comps" ${c.reach === "compartments" ? "" : "hidden"}>${chooser(choices, c.compartments)}</div>
      <button class="btn btn-quiet conn-memory-save">Save</button></details>
    <p class="meta conn-note" hidden></p>
  </div>`;
}

function chooser(choices, chosen = []) {
  const box = (label, text) => `<label class="meta"><input type="checkbox" class="conn-comp" value="${esc(label)}"
    ${chosen.includes(label) ? "checked" : ""}> ${esc(text)}</label>`;
  const group = (title, boxes) => boxes ? `<div class="searchbar" style="flex-wrap:wrap; align-items:baseline">
    <span class="meta"><b>${esc(title)}</b></span>${boxes}</div>` : "";
  return group("life areas", (choices.areas || []).map((a) => box(`area:${a}`, a)).join(""))
    + group("sources", (choices.sources || []).map((s) => box(`source:${s}`, s)).join(""))
    + group("projects", (choices.projects || []).map((p) => box(`project:${p.name}`, p.name)).join(""));
}

function form(list, choices) {
  const clients = (list.clients || []).map((c) => `<option value="${esc(c.id)}">${esc(c.label)}</option>`).join("");
  return `
  <div class="card conn-form">
    <b>Connect an app</b>
    <p class="meta">It becomes one of your agents that Hearthloom never runs: it calls in with its own key or sign-in, reads
      what you choose here, and anything it offers waits for your yes. Nothing in the vault ever reaches it.</p>
    <div class="searchbar" style="flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">app <select id="conn-client">${clients}</select></label>
      <label class="meta agent-field">name <input id="conn-name" maxlength="60" placeholder="e.g. ChatGPT"></label>
      <label class="meta agent-field">its role (optional) <input id="conn-role" maxlength="160" placeholder="e.g. my marketing lead"></label>
      <label class="meta agent-field" id="conn-signin-box" hidden>signs in with <select id="conn-signin">
        <option value="">the usual way</option><option value="oauth">OAuth</option><option value="key">its key</option></select></label>
      <label class="meta agent-field" id="conn-redirect-box" hidden>its sign-in return address (https)
        <input id="conn-redirect" maxlength="512" placeholder="https://app.example/oauth/callback"></label>
    </div>
    ${list.oauth ? "" : `<p class="meta">This node has no public https address, so apps that sign in with OAuth
      (ChatGPT, Claude on the web) can't sign in here: give it one (HEARTHLOOM_DASHBOARD_URL, https), or connect
      them to a node that has one.</p>`}
    <p class="meta" id="conn-client-hint">${esc(CLIENT_HINT.chatgpt)}</p>
    <div class="meta" style="margin-top:var(--s2)"><b>What it can see</b>. The vault never.</div>
    ${["everything_but_health", "all", "compartments"].map((key) => reachChoice(key, "everything_but_health", "")).join("")}
    <div class="conn-comps" hidden>${chooser(choices)}</div>
    ${reachChoice("none", "everything_but_health", "")}
    ${seesSwitches(list.kinds || [], list.reach_sees?.everything_but_health || {}, "new")}
    <div class="searchbar" style="flex-wrap:wrap; margin-top:var(--s2); align-items:end">
      <label class="meta"><input type="checkbox" id="conn-propose"> it may propose memories, and suggest tasks for your agents (each waits for your yes, on Tend or your Desk)</label>
      <label class="meta"><input type="checkbox" id="conn-ask"> it may use Ask, within what it can see</label>
      <label class="meta agent-field">Asks a day <input id="conn-asks" type="number" min="1" max="10000" placeholder="no limit"></label>
    </div>
    <div class="tend-actions">
      <button class="btn" id="conn-create">connect</button>
      <button class="btn btn-quiet" id="conn-cancel">cancel</button>
    </div>
    <p class="meta" id="conn-form-note" hidden></p>
  </div>`;
}

function made(m) {
  const setup = m.setup || {};
  const secret = m.key?.secret;
  const oauth = m.oauth;
  const steps = (setup.steps || []).map((s) => `<li>${esc(s)}</li>`).join("");
  return `
  <div class="card conn-made" style="border-color:var(--accent)">
    <b>${esc(m.connection?.name)} is connected</b>
    <div class="searchbar" style="margin-top:var(--s2); flex-wrap:wrap">
      <label class="meta agent-field">MCP URL <input class="conn-copyable" id="conn-url" value="${esc(m.mcp_url)}" readonly style="min-width:28em"></label>
      <button class="btn btn-quiet conn-copy" data-copy="conn-url">copy</button>
    </div>
    ${secret ? `
    <p class="meta"><b>Its key — copy it now, it will not be shown again.</b> Keep it in an environment variable or the
      app's own secret store, never in a shared file.</p>
    <div class="searchbar" style="flex-wrap:wrap">
      <input class="conn-copyable" id="conn-secret" value="${esc(secret)}" readonly style="min-width:28em">
      <button class="btn conn-copy" data-copy="conn-secret">copy</button>
    </div>` : oauth ? `
    <p class="meta"><b>Its OAuth client</b> — the app signs in with these; it never sees a key.
      ${oauth.client_secret ? "Copy the secret now: it will not be shown again." : "The secret is the one you were shown when the client was made; the app signs in again with it."}</p>
    <div class="searchbar" style="flex-wrap:wrap">
      <label class="meta agent-field">client ID <input class="conn-copyable" id="conn-client-id" value="${esc(oauth.client_id)}" readonly style="min-width:20em"></label>
      <button class="btn btn-quiet conn-copy" data-copy="conn-client-id">copy</button>
    </div>
    ${oauth.client_secret ? `<div class="searchbar" style="flex-wrap:wrap">
      <label class="meta agent-field">client secret <input class="conn-copyable" id="conn-client-secret" value="${esc(oauth.client_secret)}" readonly style="min-width:28em"></label>
      <button class="btn conn-copy" data-copy="conn-client-secret">copy</button>
    </div>` : ""}` : `<p class="meta">${esc(m.note || "")}</p>`}
    <div class="meta" style="margin-top:var(--s2)"><b>How to connect ${esc(setup.label)}</b></div>
    <ol class="meta">${steps}</ol>
    ${setup.snippet ? `<div class="searchbar" style="flex-wrap:wrap">
      <pre class="agent-script" id="conn-snippet">${esc(setup.snippet)}</pre>
      <button class="btn btn-quiet conn-copy" data-copy="conn-snippet">copy</button></div>` : ""}
    ${setup.note ? `<p class="meta">${esc(setup.note)}</p>` : ""}
    <div class="tend-actions"><button class="btn btn-quiet" id="conn-done">done</button></div>
  </div>`;
}

/** The "Connected apps" section: its rows, the form, the result. */
export function connectionsSection(list, choices) {
  if (!list) return `<p class="meta">Connected apps couldn't be read.</p>`;
  const rows = (list.connections || []).map((c) => row(c, choices || {})).join("");
  return `
    ${state.made ? made(state.made) : ""}
    <div data-connections-list>${rows || `<p class="meta">No apps connected yet. Connect ChatGPT, Claude, Claude Code, Codex or another MCP client
      and it can read the part of your record you choose — and offer memories for your review.</p>`}</div>
    ${state.open ? form(list, choices || {}) : `<div class="tend-actions"><button class="btn" id="conn-open">connect an app…</button></div>`}`;
}

const chosenMemory = (card) => {
  const reach = card.querySelector(".conn-reach:checked")?.value || "none";
  return { reach, compartments: reach === "compartments"
    ? [...card.querySelectorAll(".conn-comp:checked")].map((b) => b.value) : [] };
};

/** Wire the section: `helpers` = {api, apiPost, confirmDanger, reload, list};
    reload(true) reads again from the server, reload(false) only repaints. */
export function wireConnections(body, { api, apiPost, confirmDanger, reload, list }) {
  const note = (el, text) => { if (el) { el.hidden = false; el.textContent = text; } };
  const open = body.querySelector("#conn-open");
  if (open) open.onclick = () => { state.open = true; reload(false); };
  const cancel = body.querySelector("#conn-cancel");
  if (cancel) cancel.onclick = () => { state.open = false; reload(false); };
  const done = body.querySelector("#conn-done");
  if (done) done.onclick = () => { state.made = null; reload(false); };
  body.querySelectorAll(".conn-copyable").forEach((input) =>
    input.addEventListener("click", (e) => e.currentTarget.select()));
  body.querySelectorAll(".conn-copy").forEach((b) => {
    b.onclick = () => {
      const el = body.querySelector(`#${b.dataset.copy}`);
      navigator.clipboard?.writeText(el.value ?? el.textContent);
      b.textContent = "copied";
    };
  });
  const client = body.querySelector("#conn-client");
  const name = body.querySelector("#conn-name");
  const signIn = body.querySelector("#conn-signin");
  const signInShown = () => {
    if (!client) return;
    // ChatGPT has one way in (OAuth); the others may choose
    body.querySelector("#conn-signin-box").hidden = client.value === "chatgpt";
    body.querySelector("#conn-redirect-box").hidden = !(client.value === "other" && signIn.value === "oauth");
  };
  if (client) client.onchange = () => {
    body.querySelector("#conn-client-hint").textContent = CLIENT_HINT[client.value] || "";
    if (!name.dataset.typed) name.placeholder = `e.g. ${client.selectedOptions[0]?.textContent.split(" (")[0] || "My app"}`;
    signInShown();
  };
  if (signIn) signIn.onchange = signInShown;
  signInShown();
  if (name) name.oninput = () => { name.dataset.typed = "1"; };
  body.querySelectorAll(".conn-reach").forEach((radio) => {
    radio.onchange = () => {
      const card = radio.closest(".card");
      card.querySelector(".conn-comps").hidden = radio.value !== "compartments";
      // a new one starts with what the preset turns on; each switch can still be changed
      if (card.matches(".conn-form")) setSees(card, list?.reach_sees?.[radio.value]);
    };
  });
  const create = body.querySelector("#conn-create");
  if (create) create.onclick = async () => {
    const formNote = body.querySelector("#conn-form-note");
    const formCard = body.querySelector(".conn-form");
    const { reach, compartments } = chosenMemory(formCard);
    if (reach === "compartments" && !compartments.length) {
      note(formNote, "tick at least one area, source or project — or choose another reach");
      return;
    }
    const clientId = client.value;
    const label = (list?.clients || []).find((c) => c.id === clientId)?.label || clientId;
    const asks = Number(body.querySelector("#conn-asks").value);
    const payload = {
      name: name.value.trim() || label.split(" (")[0],
      client: clientId,
      role: body.querySelector("#conn-role").value.trim() || null,
      reach,
      compartments,
      sees: changedSees(formCard),
      ask: body.querySelector("#conn-ask").checked,
      asks_per_day: asks > 0 ? asks : null,
      may_propose: body.querySelector("#conn-propose").checked,
      sign_in: clientId === "chatgpt" ? null : (signIn.value || null),
      redirect_uri: clientId === "other" && signIn.value === "oauth"
        ? (body.querySelector("#conn-redirect").value.trim() || null) : null,
    };
    create.disabled = true;
    try {
      state.made = await apiPost("/v1/agents/connections", payload);
      state.open = false;
    } catch (err) {
      create.disabled = false;
      note(formNote, `✗ ${err.message}`);
      return;
    }
    reload(true);
  };
  // both Saves on a card save the memories and the switches in one request: its key is judged by both
  const saveCard = async (card, button) => {
    const id = card.dataset.connection;
    const c = (list?.connections || []).find((x) => x.id === id) || {};
    const say = (text) => note(card.querySelector(".conn-note"), text);
    const { reach, compartments } = chosenMemory(card);
    const known = new Set([...card.querySelectorAll(".conn-comp")].map((b) => b.value));
    const held = c.clearance || {};
    const named = reach === "everything_but_health" ? list.but_health
      : reach === "compartments" ? compartments.concat((held.compartments || []).filter((l) => !known.has(l))) : [];
    if (reach === "compartments" && !named.length) { say("Tick at least one area, source or Project."); return; }
    const sees = changedSees(card);
    const sameMemory = reach === c.reach
      && (reach !== "compartments" || [...named].sort().join() === [...(held.compartments || [])].sort().join());
    if (sameMemory && !Object.keys(sees).length) { say("Nothing changed."); return; }
    const had = c.reach !== "none" || anySees(card, true);
    if (had && !c.revoked && reach === "none" && !anySees(card) && !(await confirmDanger(endsItsKey(c.name)))) return;
    button.disabled = true;
    try {
      if (sameMemory) await apiPost("/v1/agents/sees", { id, sees });
      else await apiPost("/v1/agents/clearance", { id, sees, clearance: {
        memory: reach === "all" ? "all" : reach === "none" ? "none" : "compartments", compartments: named,
        talk: held.talk || [], boards: held.boards || [] } });
    } catch (err) { button.disabled = false; say(err.message); return; }
    reload(true);
  };
  wireSees(body, { api, apiPost, confirmDanger, changed: () => reload(true),
    save: (el, button) => saveCard(el.closest("[data-connection]"), button) });
  body.querySelectorAll("[data-connection]").forEach((card) => {
    const id = card.dataset.connection;
    const c = (list?.connections || []).find((x) => x.id === id) || {};
    const cardNote = card.querySelector(".conn-note");
    card.querySelector(".conn-memory-save").onclick = (e) => saveCard(card, e.currentTarget);
    const revoke = card.querySelector(".conn-revoke");
    if (revoke) revoke.onclick = async () => {
      const ok = await confirmDanger({
        title: `Revoke ${c.name}?`,
        body: "Its key stops working now and the app is stopped, so it can't reach Hearthloom. What it did stays in "
          + "your history. You can give it a new key and start it again later.",
        action: "revoke",
      });
      if (!ok) return;
      try {
        await apiPost(`/v1/agents/connections/${encodeURIComponent(id)}/revoke`, {});
      } catch (err) { note(cardNote, `✗ ${err.message}`); return; }
      reload(true);
    };
    const renew = async (body, confirm) => {
      if (confirm) {
        const ok = await confirmDanger(confirm);
        if (!ok) return;
      }
      try {
        state.made = await apiPost(`/v1/agents/connections/${encodeURIComponent(id)}/key`, body);
      } catch (err) { note(cardNote, `✗ ${err.message}`); return; }
      reload(true);
    };
    const key = card.querySelector(".conn-key");
    if (key) key.onclick = () => renew({}, c.revoked ? null : {
      title: `Replace ${c.name}'s key?`,
      body: c.sign_in === "oauth"
        ? "Its sign-in ends at once: the app asks you to sign in again (press Allow), with the same client ID and secret."
        : "Its current key stops working at once; paste the new one into the app.",
      action: "replace it",
    });
    const fresh = card.querySelector(".conn-new-client");
    if (fresh) fresh.onclick = () => renew({ new_client: true }, {
      title: `A new OAuth client for ${c.name}?`,
      body: "Its client ID and secret stop working at once. You'll paste the new ones into the app and sign in again "
        + "— for when the secret got out.",
      action: "make a new one",
    });
  });
}

export async function mount(host, helpers) {
  state.open = false;
  state.made = null;
  let list, choices, shownMade;
  const errors = document.createElement("div");
  host.appendChild(errors);
  const gate = () => {
    if (!state.made) host.querySelector(".conn-made")?.remove();
    if (!state.open) host.querySelector(".conn-form")?.remove();
    host.querySelector("[data-connections-list]")?.replaceChildren();
    host.querySelectorAll(".conn-comps").forEach((el) => el.replaceChildren());
    const title = host.querySelector(".conn-made > b");
    if (title) title.textContent = "Connection created";
    if (state.made?.connection) state.made.connection = { name: "App" };
    let message = host.querySelector(".conn-locked");
    if (!message) { message = document.createElement("p"); message.className = "conn-locked"; host.prepend(message); }
    message.textContent = "Unlock the vault to see or change connected apps.";
  };
  const reload = async (fetch) => {
    if (!host.isConnected) return;
    const epoch = vaultEpoch();
    if (fetch || !list) {
      const agentData = await helpers.api("/v1/agents");
      if (!host.isConnected) return;
      if (agentData.locked) {
        if (state.made && (shownMade !== state.made || !host.querySelector(".conn-made"))) {
          host.querySelector(".conn-made")?.remove();
          host.insertAdjacentHTML("beforeend", made(state.made));
          shownMade = state.made;
          wireConnections(host, { ...helpers, list: {}, reload: () => reload(true) });
        }
        gate();
        return;
      }
      list = await helpers.api("/v1/agents/connections");
      choices = agentData.compartment_choices;
    }
    if (!host.isConnected) { state.made = null; return; }
    if (epoch !== vaultEpoch()) return;
    const draft = host.querySelector(".conn-form"), issued = shownMade === state.made ? host.querySelector(".conn-made") : null;
    host.innerHTML = connectionsSection(list, choices);
    shownMade = state.made;
    errors.innerHTML = ""; host.prepend(errors);
    if (draft && host.querySelector(".conn-form")) {
      if (!draft.querySelector(".conn-comp")) draft.querySelector(".conn-comps").innerHTML = chooser(choices);
      host.querySelector(".conn-form").replaceWith(draft);
    }
    if (issued && host.querySelector(".conn-made")) host.querySelector(".conn-made").replaceWith(issued);
    wireConnections(host, { ...helpers, list, reload: (fetch) => region(errors, "connected apps", () => reload(fetch)) });
  };
  watchVault(host, (status) => {
    list = null; choices = null;
    if (status.locked) gate();
    else region(errors, "connected apps", () => reload(true));
  });
  await region(errors, "connected apps", () => reload(true));
}
