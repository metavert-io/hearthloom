// connections.js — ☰ → Agents → Connected apps: chat apps and agents
// (ChatGPT, Claude, Claude Code, Codex, any MCP client) connected to
// Hearthloom as agents it never runs. Each calls in with its own key, which
// reaches only Hearthloom's MCP endpoint and reads what its clearance allows
// — never the vault. Connecting one (or replacing its key) needs the vault
// open; revoking needs only you. The key is shown once, here.
//
// Talks to /v1/agents/connections*; the server enforces all of it.

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// each preset said in one plain sentence (all are ordinary clearances)
export const REACH = {
  everything_but_health: ["everything except health",
    "Work, personal and family memories — not health, never the vault. The suggestion for ChatGPT or Claude as a general assistant."],
  compartments: ["only what I choose", "Only the life areas, sources and Projects you tick below."],
  all: ["everything but the vault", "Your whole record except what's in the vault."],
  none: ["nothing yet", "None of your record: it gets no key until you raise what it can read."],
};

const CLIENT_HINT = {
  chatgpt: "ChatGPT signs in with OAuth (it can't send a key).",
  claude: "Claude on the web, the desktop app and your phone: paste the URL and the key.",
  claude_code: "Claude Code: one command, with the key read from an environment variable.",
  codex: "Codex: a few lines in ~/.codex/config.toml, the key read from an environment variable.",
  other: "Any MCP client that can send an Authorization header.",
};

const state = { open: false, made: null };

const when = (t) => (t ? String(t).replace("T", " ").slice(0, 16) : "never");

function reachText(c) {
  if (c.reach === "compartments") return `only ${(c.compartments || []).join(", ") || "—"}`;
  return (REACH[c.reach] || [c.reach])[0];
}

function row(c) {
  const status = c.revoked ? "revoked" : c.stopped ? "stopped" : "on";
  return `
  <div class="card" data-connection="${esc(c.id)}">
    <div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <b>${esc(c.name)}</b><span class="meta">${esc(c.client_label)}</span>
      <span class="task-tag plain-tag">${esc(status)}</span>
      <span class="meta">reads ${esc(reachText(c))} · Ask ${c.ask ? "on" : "off"}${c.ask && c.asks_per_day ? ` (${esc(c.asks_per_day)} a day)` : ""}
        · ${c.may_propose ? "may propose memories" : "reads only"} · last used ${esc(when(c.last_used_at))}</span>
      ${c.revoked ? "" : `<button class="btn btn-quiet conn-revoke">revoke…</button>`}
      <button class="btn btn-quiet conn-key">${c.revoked ? "give it a new key" : "replace its key"}</button>
    </div>
    ${c.role ? `<p class="meta">${esc(c.role)}</p>` : ""}
    <p class="meta">To change what it can read: <code>hearthloom agents clearance ${esc(c.name)} --memory all</code>
      (or <code>--compartments area:work,…</code>). Stop or start it from its card above.</p>
    <p class="meta conn-note" hidden></p>
  </div>`;
}

function chooser(choices) {
  const box = (label, text) => `<label class="meta"><input type="checkbox" class="conn-comp" value="${esc(label)}"> ${esc(text)}</label>`;
  const group = (title, boxes) => boxes ? `<div class="searchbar" style="flex-wrap:wrap; align-items:baseline">
    <span class="meta"><b>${esc(title)}</b></span>${boxes}</div>` : "";
  return group("life areas", (choices.areas || []).map((a) => box(`area:${a}`, a)).join(""))
    + group("sources", (choices.sources || []).map((s) => box(`source:${s}`, s)).join(""))
    + group("projects", (choices.projects || []).map((p) => box(`project:${p.name}`, p.name)).join(""));
}

function form(list, choices) {
  const clients = (list.clients || []).map((c) => `<option value="${esc(c.id)}">${esc(c.label)}</option>`).join("");
  const reach = (key) => `<label class="meta" style="display:block; margin-top:var(--s1)">
    <input type="radio" name="conn-reach" class="conn-reach" value="${key}" ${key === "everything_but_health" ? "checked" : ""}>
    <b>${esc(REACH[key][0])}</b>${key === "everything_but_health" ? ` <span class="task-tag plain-tag">suggested</span>` : ""} — ${esc(REACH[key][1])}</label>`;
  return `
  <div class="card conn-form">
    <b>Connect an app</b>
    <p class="meta">It becomes one of your agents that Hearthloom never runs: it calls in with its own key, reads what you
      choose here, and anything it offers waits for your yes. Nothing in the vault ever reaches it.</p>
    <div class="searchbar" style="flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">app <select id="conn-client">${clients}</select></label>
      <label class="meta agent-field">name <input id="conn-name" maxlength="60" placeholder="e.g. ChatGPT"></label>
      <label class="meta agent-field">its role (optional) <input id="conn-role" maxlength="160" placeholder="e.g. my marketing lead"></label>
    </div>
    <p class="meta" id="conn-client-hint">${esc(CLIENT_HINT.chatgpt)}</p>
    <div class="meta" style="margin-top:var(--s2)"><b>What it can read of your record</b></div>
    ${reach("everything_but_health")}${reach("compartments")}
    <div class="conn-comps" hidden>${chooser(choices)}</div>
    ${reach("all")}${reach("none")}
    <div class="searchbar" style="flex-wrap:wrap; margin-top:var(--s2); align-items:end">
      <label class="meta"><input type="checkbox" id="conn-propose"> it may propose memories (each waits for your yes on Tend)</label>
      <label class="meta"><input type="checkbox" id="conn-ask"> it may use Ask, within what it can read</label>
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
    </div>` : `<p class="meta">${esc(m.note || "")}</p>`}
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
  const rows = (list.connections || []).map(row).join("");
  return `
    ${state.made ? made(state.made) : ""}
    ${rows || `<p class="meta">No apps connected yet. Connect ChatGPT, Claude, Claude Code, Codex or another MCP client
      and it can read the part of your record you choose — and offer memories for your review.</p>`}
    ${state.open ? form(list, choices || {}) : `<div class="tend-actions"><button class="btn" id="conn-open">connect an app…</button></div>`}`;
}

/** Wire the section: `helpers` = {apiPost, confirmDanger, reload, list};
    reload(true) reads again from the server, reload(false) only repaints. */
export function wireConnections(body, { apiPost, confirmDanger, reload, list }) {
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
  if (client) client.onchange = () => {
    body.querySelector("#conn-client-hint").textContent = CLIENT_HINT[client.value] || "";
    if (!name.dataset.typed) name.placeholder = `e.g. ${client.selectedOptions[0]?.textContent.split(" (")[0] || "My app"}`;
  };
  if (name) name.oninput = () => { name.dataset.typed = "1"; };
  body.querySelectorAll(".conn-reach").forEach((radio) => {
    radio.onchange = () => {
      body.querySelector(".conn-comps").hidden = body.querySelector(".conn-reach:checked")?.value !== "compartments";
    };
  });
  const create = body.querySelector("#conn-create");
  if (create) create.onclick = async () => {
    const formNote = body.querySelector("#conn-form-note");
    const reach = body.querySelector(".conn-reach:checked")?.value || "everything_but_health";
    const compartments = reach === "compartments"
      ? [...body.querySelectorAll(".conn-comp:checked")].map((b) => b.value) : [];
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
      ask: body.querySelector("#conn-ask").checked,
      asks_per_day: asks > 0 ? asks : null,
      may_propose: body.querySelector("#conn-propose").checked,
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
  body.querySelectorAll("[data-connection]").forEach((card) => {
    const id = card.dataset.connection;
    const c = (list?.connections || []).find((x) => x.id === id) || {};
    const cardNote = card.querySelector(".conn-note");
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
    const key = card.querySelector(".conn-key");
    if (key) key.onclick = async () => {
      if (!c.revoked) {
        const ok = await confirmDanger({
          title: `Replace ${c.name}'s key?`,
          body: "Its current key stops working at once; paste the new one into the app.",
          action: "replace it",
        });
        if (!ok) return;
      }
      try {
        state.made = await apiPost(`/v1/agents/connections/${encodeURIComponent(id)}/key`, {});
      } catch (err) { note(cardNote, `✗ ${err.message}`); return; }
      reload(true);
    };
  });
}
