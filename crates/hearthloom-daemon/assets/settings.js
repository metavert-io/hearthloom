import { watchVault, vaultEpoch, configurationRoute, heading, focusHeading, directoryRows, updateDirectoryState, wireSearch, region } from "/assets/configuration.js";
import { PASS_COPY } from "/assets/settings-background.js";
import { connectionCatalog, connectedRows, CONNECTION_PATHS } from "/assets/integrations-index.js";

export const SETTINGS = [
  ["profile", "Profile & identities", "You", "name email avatar picture bio phone claim identity"],
  ["privacy", "Privacy & access", "You", "vault lock private hide rules domain term place origin notes export backup download delete remove erase security keys trusted sources diagnostics"],
  ["appearance", "Appearance", "You", "theme light dark color"],
  ["connections", "Connections & imports", "Your Hearthloom", "integrations Slack Gmail calendar AI providers embers apps phone"],
  ["ai", "AI providers", "Your Hearthloom", "models tiers reasoning effort API keys Anthropic OpenAI Gemini Grok custom"],
  ["background", "Background work", "Your Hearthloom", `automation daily weekly monthly photo day finalize health day finalize trip reconcile visit finalize record lint schedule cadence model tier run pause digest chapters friend activity ember removals gmail live pull semantic pairs opportunity scan relationship briefs living topic pages weekly review ${Object.values(PASS_COPY).flat().join(" ")}`],
  ["devices", "Devices & sync", "Your Hearthloom", "peering pair machines nodes local imports thinking always on"],
  ["sharing", "Sharing", "Your Hearthloom", "network friends groups grants ledger permissions"],
  ["costs", "Costs", "Maintenance", "spend budget usage tokens models billing money price dollars spending"],
  ["system", "System", "Maintenance", "health monitoring logs updates version upgrade"],
  ["setup", "Setup & help", "Maintenance", "welcome onboarding new user mode reminders restore help start"],
];
const rows = SETTINGS.map(([id, name, group, words]) => ({ id, name, group, words, href: `#/settings/${id}` }));
const extra = [
  { name: "Trusted source ownership", words: "repositories publications git substack mine own", href: "#/settings/ownership" },
  { name: "Error reports", words: "privacy diagnostics telemetry crash consent", href: "#/settings/diagnostics" },
  { name: "API keys", words: "security token revoke requests access", href: "#/settings/keys" },
  { name: "Agent access & rules", words: "permissions read write approvals ask supervision limits sandbox secrets", href: "#/agents/rules" },
  ...connectionCatalog().filter((r) => r.id !== "ai"),
];

export function settingsDirectory(directory = rows) {
  return ["You", "Your Hearthloom", "Maintenance"].map((group) =>
    `<section class="config-panel"><h2>${group}</h2>${directoryRows(directory.filter((r) => r.group === group))}</section>`).join("");
}

export async function mount(view, helpers) {
  const route = configurationRoute();
  const part = route?.part || "";
  view.classList.add("configuration");
  if (!part) {
    view.innerHTML = `<h1 class="pagehead" tabindex="-1">Settings</h1>
      <label class="config-search">Find a setting<input type="search" placeholder="Name or everyday words" autocomplete="off"></label>
      <div data-search-results></div>`;
    const directory = rows.map((r) => ({ ...r }));
    wireSearch(view, [...directory, ...extra], (matches) => matches ? directoryRows(matches) : settingsDirectory(directory), route?.search);
    const statusHost = view.querySelector("[data-search-results]");
    const set = (id, state, attention = false) => {
      if (!statusHost.isConnected) return;
      const row = directory.find((r) => r.id === id);
      Object.assign(row, { state, attention });
      updateDirectoryState(statusHost, row);
    };
    watchVault(statusHost, (status) => {
      set("privacy", status.locked ? "Vault locked" : "Vault open");
      set("costs", ""); set("connections", "");
      loadDirectoryStates(helpers.api, set);
    });
    loadDirectoryStates(helpers.api, set);
    focusHeading(view);
    return;
  }
  if (part === "ai" || part === "connections") {
    location.replace(part === "ai" ? "#/integrations/ai" : "#/integrations");
    return;
  }
  const titles = { ownership: "Trusted source ownership", diagnostics: "Error reports", keys: "API keys", updates: "Updates", health: "Health & logs", vault: "Vault, privacy rules & export" };
  const title = rows.find((r) => r.href.endsWith(`/${part}`))?.name || (Object.hasOwn(titles, part) ? titles[part] : null);
  if (!title) {
    view.innerHTML = heading("Setting not found") + `<p><a href="#/settings">Find a setting</a></p>`;
    focusHeading(view);
    return;
  }
  view.innerHTML = heading(title) + `<div id="settings-subject"></div>`;
  focusHeading(view);
  const host = view.querySelector("#settings-subject");
  const { api, apiPost, apiDelete, confirmDanger } = helpers;
  const links = (items) => { host.innerHTML = directoryRows(items.map(([name, href]) => ({ name, href }))); };
  await region(host, title.toLowerCase(), async () => {
    if (part === "profile") return (await import("/assets/settings-profile.js")).mount(host, helpers);
    if (part === "background") return (await import("/assets/settings-background.js")).mount(host, helpers);
    if (part === "ownership") return (await import("/assets/owned.js")).mountList(host, { api, apiPost, apiDelete, confirmDanger });
    if (part === "privacy") return links([
      ["Vault, privacy rules & export", "#/settings/vault"], ["API keys", "#/settings/keys"],
      ["Trusted source ownership", "#/settings/ownership"], ["Error reports", "#/settings/diagnostics"],
      ["Agent access & rules", "#/agents"], ["Apps using Hearthloom", "#/integrations/apps"],
    ]);
    if (part === "system") return links([["Health & logs", "#/settings/health"], ["Updates", "#/settings/updates"]]);
    if (part === "appearance") {
      const current = document.documentElement.dataset.theme || "night";
      host.innerHTML = `<div class="config-panel"><label>Theme<select id="settings-theme"><option value="night">Dark</option><option value="daylight">Light</option></select></label></div>`;
      const select = host.querySelector("select");
      select.value = current;
      select.onchange = () => helpers.setTheme(select.value);
      return;
    }
    if (part === "setup") {
      const onboarding = await api("/v1/onboarding");
      host.innerHTML = `<div class="config-panel"><a class="btn" href="#/welcome">Open setup</a>
        <label class="config-check"><input type="checkbox" ${["", "active"].includes(onboarding.state) ? "checked" : ""}>Setup reminders</label>
        <p class="meta">Show the welcome flow and reminder banner until setup is finished.</p><p role="status"></p></div>`;
      host.querySelector("input").onchange = async (e) => {
        const on = e.target.checked;
        try { await window.setOnboarding(on ? "active" : "done"); host.querySelector("[role=status]").textContent = "Saved"; }
        catch { e.target.checked = !on; host.querySelector("[role=status]").textContent = "Couldn't save reminders. Try again."; }
      };
      return;
    }
    if (part === "diagnostics") {
      const t = await api("/v1/settings/telemetry");
      if (!t.configured) { host.innerHTML = `<p>Error reporting isn't configured for this build.</p>`; return; }
      host.innerHTML = `<div class="config-panel"><label class="config-check"><input type="checkbox" ${t.enabled ? "checked" : ""}>Share error reports</label>
        <p>Sends crash reports and performance timings to this build's error-tracking service. No memories, request bodies or credentials are sent.</p>
        <p>Off means nothing is sent.${!t.explicit_choice && t.default_optin ? " This hosted build turns it on by default." : ""}</p><p role="status"></p></div>`;
      host.querySelector("input").onchange = async (e) => {
        const on = e.target.checked;
        try { const saved = await apiPost("/v1/settings/telemetry", { enabled: on }); e.target.checked = saved.enabled; host.querySelector("[role=status]").textContent = "Saved"; }
        catch { e.target.checked = !on; host.querySelector("[role=status]").textContent = "Couldn't save error reporting. Try again."; }
      };
      return;
    }
    await helpers.subject(part, host);
    if (!host.isConnected) return;
    view.classList.add("configuration");
  });
}

export async function loadDirectoryStates(api, set) {
  const epoch = vaultEpoch();
  const value = (id, text, attention = false) => { if (epoch === vaultEpoch()) set(id, text, attention); };
  const read = async (id, path, describe) => {
    try { const data = await api(path); const [text, attention] = await describe(data); value(id, text, attention); }
    catch { /* A directory remains useful when a state check fails. */ }
  };
  await Promise.all([
    read("privacy", "/v1/vault", (s) => [s.locked ? "Vault locked" : "Vault open"]),
    read("ai", CONNECTION_PATHS.ai, async (s) => !s.active && !s.configured && (await api(CONNECTION_PATHS.imports).catch(() => null))?.llm_delegated ? ["On your other node", false] : [s.blocked ? "Needs attention" : s.active ? s.active_provider || "Active" : s.configured ? "Waiting for restart" : "Not set up", !!s.blocked || !s.active]),
    read("background", "/v1/settings/automations", (s) => {
      const active = s.automations.filter((a) => a.enabled);
      const running = active.filter((a) => a.running).length;
      const failed = s.automations.filter((a) => a.last_failed_at).length;
      const waiting = s.automations.filter((a) => a.enabled && !a.running && a.scheduled_here !== false && a.llm && !s.llm_configured).length;
      return [[failed ? `${failed} failed` : "", waiting ? `${waiting} waiting for an AI provider` : ""].filter(Boolean).join(" · ") || (running ? `${running} running` : !active.length ? "Paused" : active.every((a) => a.scheduled_here === false) ? "Runs on another node" : active.some((a) => a.waiting_for) ? "Waiting for a connection" : "On schedule"), !!failed || !!waiting];
    }),
    read("devices", "/v1/peer", (s) => [s.paired || s.inbound ? `1 peer${s.last?.ts || s.inbound?.last_contact ? ` · ${s.last && !s.last.ok ? "Sync failed" : `Last sync ${new Date(s.last?.ts || s.inbound.last_contact).toLocaleDateString()}`}` : " · No sync yet"}` : "No peers", !!s.last && !s.last.ok]),
    read("costs", "/v1/llm/spend", (s) => [s.month?.cost_usd == null ? "" : `$${Number(s.month.cost_usd).toFixed(2)} this month`]),
    read("system", "/v1/version", (s) => [s.update_available ? "Update available" : s.current ? `v${s.current}` : "", !!s.update_available]),
    (async () => {
      try {
        const entries = await Promise.all(Object.entries(CONNECTION_PATHS).map(async ([id, path]) => {
          const item = await api(path);
          return [id, id === "apps" && !item.locked ? await api("/v1/agents/connections") : item];
        }));
        const states = Object.fromEntries(entries);
        if (states.apps?.locked) { value("connections", "Unlock to see connections"); return; }
        const connected = connectedRows(states), attention = connected.filter((r) => r.attention).length;
        value("connections", `${connected.filter((r) => r.id !== "ai" || states.ai?.active || states.ai?.configured).length} connections${attention ? ` · ${attention} need${attention === 1 ? "s" : ""} attention` : ""}`, !!attention);
      } catch { /* No total is better than a partial count. */ }
    })(),
  ]);
}
