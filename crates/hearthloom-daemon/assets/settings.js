import { configurationRoute, heading, focusHeading, directoryRows, wireSearch, region } from "/assets/configuration.js";
import { connectionCatalog } from "/assets/integrations-index.js";

export const SETTINGS = [
  ["profile", "Profile & identities", "You", "name email avatar picture bio phone claim identity"],
  ["privacy", "Privacy & access", "You", "vault lock private hide rules domain term place origin notes export security keys trusted sources diagnostics"],
  ["appearance", "Appearance", "You", "theme light dark color"],
  ["connections", "Connections & imports", "Your Hearthloom", "integrations Slack Gmail calendar AI providers embers apps phone"],
  ["ai", "AI providers", "Your Hearthloom", "models tiers reasoning effort API keys Anthropic OpenAI Gemini Grok custom"],
  ["background", "Background work", "Your Hearthloom", "automation daily weekly monthly schedule cadence model tier run pause digest chapters friend activity ember removals gmail pull photo health trip visit semantic pairs opportunity relationship briefs lint living topic pages weekly review"],
  ["devices", "Devices & sync", "Your Hearthloom", "peering pair machines nodes local imports thinking always on"],
  ["sharing", "Sharing", "Your Hearthloom", "network friends groups grants ledger permissions"],
  ["costs", "Costs", "Maintenance", "spend budget usage tokens models billing"],
  ["system", "System", "Maintenance", "health monitoring logs updates version upgrade"],
  ["setup", "Setup & help", "Maintenance", "welcome onboarding new user mode reminders restore"],
];
const rows = SETTINGS.map(([id, name, group, words]) => ({ name, group, words, href: `#/settings/${id}` }));
const extra = [
  { name: "Trusted source ownership", words: "repositories publications git substack mine own", href: "#/settings/ownership" },
  { name: "Error reports", words: "privacy diagnostics telemetry crash consent", href: "#/settings/diagnostics" },
  { name: "API keys", words: "security token revoke requests access", href: "#/settings/keys" },
  { name: "Agent access & rules", words: "permissions read write approvals ask supervision limits sandbox secrets", href: "#/agents/rules" },
  ...connectionCatalog().filter((r) => r.id !== "ai"),
];

export function settingsDirectory() {
  return ["You", "Your Hearthloom", "Maintenance"].map((group) =>
    `<section class="config-panel"><h2>${group}</h2>${directoryRows(rows.filter((r) => r.group === group))}</section>`).join("");
}

export async function mount(view, helpers) {
  const route = configurationRoute();
  const part = route?.part || "";
  view.classList.add("configuration");
  if (!part) {
    view.innerHTML = `<h1 class="pagehead" tabindex="-1">Settings</h1>
      <label class="config-search">Find a setting<input type="search" placeholder="Name or everyday words" autocomplete="off"></label>
      <div data-search-results></div>`;
    wireSearch(view, [...rows, ...extra], (matches) => matches ? directoryRows(matches) : settingsDirectory(), route?.search);
    focusHeading(view);
    return;
  }
  if (part === "ai" || part === "connections") {
    location.replace(part === "ai" ? "#/integrations/ai" : "#/integrations");
    return;
  }
  const titles = { ownership: "Trusted source ownership", diagnostics: "Error reports", keys: "API keys", updates: "Updates", health: "Health & logs", vault: "Vault, privacy rules & export" };
  const title = rows.find((r) => r.href.endsWith(`/${part}`))?.name || titles[part];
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
