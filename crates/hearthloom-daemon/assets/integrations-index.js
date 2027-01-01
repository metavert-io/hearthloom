import { watchVault, vaultEpoch, escape as esc, directoryRows, wireSearch, region } from "/assets/configuration.js";
import { IMPORTS, importId, importStatusKey } from "/assets/integration-imports.js";

const CONNECTIONS = [
  ["ai", "AI providers", "Thinking & search", "Anthropic OpenAI Gemini Grok custom API key models tiers reasoning effort"],
  ["embeddings", "Semantic search", "Thinking & search", "local model embeddings meaning download"],
  ["gmail", "Gmail", "Mail, calendars & messages", "Google email mailbox password aliases watch live pull drafts"],
  ["calendar", "Google Calendar", "Mail, calendars & messages", "free busy availability hours OAuth scheduling"],
  ["slack", "Slack", "Mail, calendars & messages", "messages channels notifications bot tokens ask pairing quiet hours"],
  ["phone", "Phone & tablet", "Devices & files", "pair device QR health photos visits calendar alone"],
  ["vehicles", "Cars & location", "Devices & files", "car drives trip driver attribution"],
  ["hearthfs", "HearthFS folders", "Devices & files", "mount virtual filesystem files semantic"],
  ["apps", "Apps using Hearthloom", "Apps & embers", "ChatGPT Claude Codex MCP connected apps OAuth keys access sees"],
  ["embers", "Embers", "Apps & embers", "plugins extensions installed available registry install local zip update consent"],
];
export const connectionCatalog = () => [
  ...CONNECTIONS.map(([id, name, group, words]) => ({ id, name, group, words, href: `#/integrations/${id}` })),
  ...IMPORTS.map((e) => ({ id: importId(e), name: e.name, group: "Imports", words: `${e.what} ${e.local} ${e.obtain}`, href: `#/integrations/imports/${importId(e)}` })),
];
export const CONNECTION_PATHS = { ai: "/v1/integrations/anthropic", embeddings: "/v1/integrations/embeddings", gmail: "/v1/integrations/gmail", calendar: "/v1/calendar", slack: "/v1/channels", hearthfs: "/v1/integrations/hearthfs", embers: "/v1/plugins", remoteEmbers: "/v1/plugins/peer", apps: "/v1/agents", keys: "/v1/keys", vehicles: "/v1/vehicles", imports: "/v1/integrations/imports" };
const when = (ts) => ts ? new Date(ts).toLocaleString([], { dateStyle: "short", timeStyle: "short" }) : "Not recorded";

export function connectedRows(states) {
  const rows = [];
  const add = (id, name, state, host = "This node", success = null, attention = false, action = "Manage", href) => {
    const row = { id, name, state, host, success, attention, action, href: href || `#/integrations/${id}` };
    rows.push(row);
    return row;
  };
  const ai = states.ai;
  if (ai?.active || ai?.configured) add("ai", "AI providers", ai.blocked ? "Provider needs attention" : ai.active ? `${ai.active_provider || "AI"} active` : "Waiting for restart", "This node", null, !!ai.blocked || !ai.active, ai.blocked || !ai.active ? "Check setup" : "Manage");
  if (ai && !ai.active && !ai.configured) add("ai", "AI providers", states.imports?.llm_delegated ? "Your other node does the thinking" : "Not set up · most features are waiting", "This node", null, !states.imports?.llm_delegated, "Set up AI");
  const emb = states.embeddings;
  if (emb && (emb.active || emb.present || emb.downloading || emb.error)) add("embeddings", "Semantic search", emb.error ? "Download failed" : emb.active ? "Active" : emb.downloading ? "Downloading" : "Waiting for restart", "This node", null, !!emb.error);
  for (const mb of states.gmail?.mailboxes || []) {
    const w = mb.watch || {};
    add("gmail", mb.address || "Gmail", w.last_error ? "Needs attention" : w.state || "Connected", "This node", w.last_check, !!w.last_error, w.last_error ? "Check mailbox" : "Manage");
  }
  if (states.gmail?.configured && !states.gmail.mailboxes?.length) add("gmail", "Gmail", "Connected", "This node", states.gmail.last_ran_at);
  for (const node of states.gmail?.also_watching || []) add("gmail", "Gmail", "Watching on another node", node);
  const cal = states.calendar;
  if (cal?.connected || (cal?.client && cal.client_source === "own") || cal?.pending || cal?.sign_in_error) add("calendar", "Google Calendar", cal.sign_in_error ? "Needs attention" : cal.connected ? "Connected" : "Finish connecting", "This node", null, !cal.connected || !!cal.sign_in_error, cal.connected ? "Manage" : "Finish setup");
  for (const entry of states.slack?.channels || []) {
    const c = entry.channel;
    if (!c) continue;
    const attention = !!c.problem || ["no_tokens", "connected"].includes(c.status);
    add("slack", entry.name, c.problem ? "Needs attention" : ({ paired: "On", paused: "Paused", no_tokens: "Needs tokens", connected: "Not paired" }[c.status] || c.status), c.host?.name || "This node", c.last_sent, attention, attention ? "Review Slack" : "Manage");
  }
  const fs = states.hearthfs;
  if (fs?.enabled) add("hearthfs", "HearthFS", fs.online ? "Mounted" : "Mount offline", "This node", null, !fs.online);
  for (const p of states.embers?.plugins || []) add("embers", p.name, !p.enabled ? "Off" : p.running ? "Running" : "On", p.runner?.node || "This node", null, false, "Manage ember");
  for (const p of states.remoteEmbers?.plugins || []) {
    if (!(states.embers?.plugins || []).some((local) => local.name === p.name)) add("embers", p.name, p.running ? "Running" : p.enabled ? "On" : "Off", "Other node");
  }
  const apps = states.apps;
  if (apps?.locked) add("apps", "Apps using Hearthloom", "Unlock to see connections", "Access restricted", null, false, "Open apps");
  else for (const c of apps?.connections || []) {
    if (c.revoked) continue;
    add("apps", c.name, c.stopped ? "Stopped" : "Connected", "External app", null, c.stopped, "Manage app").activity = c.last_used_at;
  }
  for (const k of states.keys?.keys || []) {
    if (states.apps?.locked || k.revoked_at || !k.name?.startsWith("paired device")) continue;
    add("phone", k.name, "Paired", "Your device").activity = k.last_used_at;
  }
  for (const c of states.vehicles?.vehicles || []) add("vehicles", c.name || "Car", "Recorded", "This node");
  const imports = states.imports;
  for (const e of IMPORTS) {
    const key = importStatusKey(e), last = imports?.last?.[key], interp = imports?.interpreting?.[key];
    const running = imports?.running?.includes(key);
    if (!last && !interp && !running) continue;
    const blocked = interp?.pending && imports.llm_blocked;
    const away = interp?.pending && (imports.llm_delegated || imports.llm_here === false);
    add(`imports/${importId(e)}`, e.name, running ? "Importing" : interp?.failed ? "Interpretation failed" : blocked ? "AI provider needs attention" : interp?.pending ? "Finding people, places & connections" : "Imported", away ? "Your always-on node" : "This node", last?.ts, !!interp?.failed || !!blocked, "Open import");
  }
  return rows.sort((a, b) => Number(b.attention) - Number(a.attention) || Number(b.id === "ai") - Number(a.id === "ai") || a.name.localeCompare(b.name));
}

export function overviewHTML(rows, offset = 0) {
  const shown = rows.slice(offset, offset + 8);
  return `<ul class="connection-rows">${shown.map((r) => `<li class="${r.attention ? "needs-attention" : ""}">
    <div><h2>${esc(r.name)}</h2><p>${esc(r.state)} · ${esc(r.host)}</p>${r.success || r.activity ? `<small>${r.success ? `Last success: ${esc(when(r.success))}` : ""}${r.activity ? ` Last used: ${esc(when(r.activity))}` : ""}</small>` : ""}</div>
    <a class="btn btn-quiet" href="${esc(r.href)}" aria-label="${esc(r.action)}: ${esc(r.name)}">${esc(r.action)}</a></li>`).join("")}</ul>
    ${rows.length ? "" : "<p>No connections yet. Choose Add a connection.</p>"}
    <nav class="view-links" aria-label="Connection pages">${offset ? `<a href="#/integrations/connected/${Math.max(0, offset - 8)}">Previous connections</a>` : ""}
    ${offset + 8 < rows.length ? `<a href="#/integrations/connected/${offset + 8}">More connections (${rows.length - offset - 8})</a>` : ""}</nav>`;
}

export async function mountIndex(view, helpers, part = "", initial = "") {
  if (part === "add" || part === "imports") {
    const rows = connectionCatalog().filter((r) => part !== "imports" || r.group === "Imports");
    view.innerHTML = `<label class="config-search">${part === "imports" ? "Find an import source" : "Find a connection"}<input type="search" autocomplete="off"></label><div data-search-results></div>`;
    wireSearch(view, rows, (matches) => matches ? directoryRows(matches) : [...new Set(rows.map((r) => r.group))].map((g) =>
      `<section class="config-panel"><h2>${g}</h2>${directoryRows(rows.filter((r) => r.group === g))}</section>`).join(""), initial);
    return;
  }
  view.innerHTML = `<div class="connection-errors"></div><div class="connected-list"><p>Loading connections…</p></div>
    <nav class="view-links" aria-label="Connection tools"><a href="#/integrations/access">API access & activity</a><a href="#/settings/devices">Devices & sync</a></nav>`;
  const paths = CONNECTION_PATHS;
  const states = {};
  let loaded = false;
  const list = view.querySelector(".connected-list");
  const render = () => {
    if (!view.isConnected || !loaded) return;
    const rows = connectedRows(states);
    const requested = Number(part.split("/")[1]) || 0;
    if (!rows.length && Object.keys(states).length < Object.keys(paths).length) { list.innerHTML = "<p>Some connections could not be checked. Retry the failed checks above.</p>"; return; }
    list.innerHTML = overviewHTML(rows, Math.max(0, Math.min(requested, Math.floor(Math.max(0, rows.length - 1) / 8) * 8)));
  };
  const checks = new Map();
  for (const [id, path] of Object.entries(paths)) {
    const error = document.createElement("div");
    view.querySelector(".connection-errors").appendChild(error);
    checks.set(id, () => region(error, connectionCatalog().find((r) => r.id === id)?.name || (id === "remoteEmbers" ? "embers on the other node" : id), async () => {
      const epoch = vaultEpoch();
      const value = await helpers.api(path);
      const result = id === "apps" && !value.locked ? await helpers.api("/v1/agents/connections") : value;
      if (epoch !== vaultEpoch()) return;
      states[id] = result;
      error.innerHTML = "";
      render();
    }));
  }
  watchVault(view, (status) => {
    if (status.locked) { states.apps = { locked: true }; states.vehicles = null; states.imports = null; render(); }
    for (const id of ["apps", "imports", "vehicles", "keys"]) checks.get(id)();
  });
  await Promise.all([...checks.values()].map((check) => check()));
  loaded = true;
  render();
}
