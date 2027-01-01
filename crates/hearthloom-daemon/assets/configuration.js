import { loadError } from "/assets/supervision.js";

export const escape = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

export function configurationRoute(hash = location.hash) {
  const match = hash.match(/^#\/(settings|integrations)(?:\/([^?#]*))?(?:\?([^#]*))?(?:#(.*))?$/);
  if (!match) return null;
  const [, page, path = "", query = "", anchor = ""] = match;
  const params = new URLSearchParams(query);
  let part = path || anchor || params.get("section") || params.get("tab") || "";
  try { part = decodeURIComponent(part); } catch { part = ""; }
  const aliases = page === "settings" ? {
    automations: "background", rhythm: "background", "settings-list": "background",
    "set-profile-card": "profile", "set-id-current": "profile", "set-owned": "ownership", "set-owned-card": "ownership",
    "set-telemetry-card": "diagnostics", "set-newuser": "setup", ai: "ai",
  } : {
    anthropic: "ai", "int-anthropic": "ai", "int-embeddings": "embeddings", "int-gmail": "gmail",
    "int-calendar": "calendar", "int-channels": "slack", "int-pair": "phone", pair: "phone",
    "int-hearthfs": "hearthfs", "int-agents": "access", "int-imports": "imports",
    "int-plugins": "embers", plugins: "embers", "int-vehicles": "vehicles", agents: "apps",
  };
  return { page, part: Object.hasOwn(aliases, part) ? aliases[part] : part, search: params.get("q") || "" };
}

export function heading(title, parent = "settings", trail = "") {
  return `<nav class="view-links" aria-label="Breadcrumb"><a href="#/${parent}">${parent === "settings" ? "Settings" : "Integrations"}</a>${trail}</nav>
    <h1 class="pagehead" tabindex="-1">${escape(title)}</h1>`;
}

export function focusHeading(view) {
  const h = view.querySelector("h1");
  if (h) { h.tabIndex = -1; h.focus(); }
}

export async function region(host, name, draw) {
  if (!host || !host.isConnected) return;
  try { await draw(); } catch { if (host.isConnected) loadError(host, name, () => region(host, name, draw)); }
}

export const directoryRows = (rows) => `<ul class="config-rows">${rows.map((r) =>
  `<li><a href="${escape(r.href)}"><span>${escape(r.name)}</span>${r.state ? `<small class="${r.attention ? "needs-attention" : ""}">${escape(r.state)}</small>` : ""}<span aria-hidden="true">›</span></a></li>`).join("")}</ul>`;

export function updateDirectoryState(host, row) {
  for (const link of host.querySelectorAll(".config-rows a")) {
    if (link.getAttribute("href") !== row.href) continue;
    let state = link.querySelector("small");
    if (!row.state) { state?.remove(); continue; }
    if (!state) { state = document.createElement("small"); link.insertBefore(state, link.lastElementChild); }
    state.className = row.attention ? "needs-attention" : "";
    state.textContent = row.state;
  }
}

export function wireSearch(view, rows, paint, initial = "") {
  const field = view.querySelector("input[type=search]");
  const results = view.querySelector("[data-search-results]");
  const update = () => {
    const words = field.value.toLowerCase().trim().split(/\s+/).filter(Boolean);
    const matches = rows.filter((r) => words.every((w) => `${r.name} ${r.words || ""}`.toLowerCase().includes(w)));
    results.innerHTML = words.length && !matches.length ? `<p>No matches. <a href="${rows[0]?.href.startsWith("#/settings") ? "#/settings" : "#/integrations/add"}">Open the directory</a></p>` : paint(words.length ? matches : null);
    if (words.length && !matches.length) {
      const link = results.querySelector?.("a");
      if (link) link.onclick = (event) => {
        if (location.hash !== link.getAttribute("href")) return;
        event.preventDefault(); field.value = ""; update(); field.focus();
      };
    }
  };
  field.value = initial;
  field.addEventListener("input", update);
  update();
  return update;
}

export function disclosure(key, title, value, content) {
  return `<details class="config-group" data-group="${escape(key)}"><summary><h3>${escape(title)}</h3>
    <span class="config-value">${escape(value)}</span><span class="config-dirty" hidden>Unsaved changes</span></summary>
    <div class="config-fields">${content}</div></details>`;
}

// Native details keeps the very same controls alive while a group is closed.
const dirtyGroups = new WeakSet();
export function wireDirty(host) {
  host.querySelectorAll("[data-group]").forEach((group) => {
    if (dirtyGroups.has(group)) return;
    dirtyGroups.add(group);
    const fields = () => [...group.querySelectorAll("input, select, textarea, .agent-mode")];
    const value = (el) => el.classList.contains("agent-mode") ? el.classList.contains("on")
      : el.type === "checkbox" || el.type === "radio" ? el.checked : el.value;
    const saved = new Map(fields().map((el) => [el, value(el)]));
    const update = () => {
      const current = fields();
      for (const el of current) if (!saved.has(el)) saved.set(el, value(el));
      group.querySelector(".config-dirty").hidden = current.every((el) => saved.get(el) === value(el));
    };
    group.addEventListener("input", update);
    group.addEventListener("change", update);
    group.addEventListener("config-saved", (event) => {
      for (const el of fields()) if (!event.detail?.selector || el.matches(event.detail.selector)) saved.set(el, value(el));
      update();
    });
  });
}

export function unsavedConfiguration(host) {
  return !!host.querySelector(".config-dirty:not([hidden])");
}

export async function leaveConfiguration(host, confirmDanger) {
  if (!unsavedConfiguration(host)) return true;
  return !!await confirmDanger({ title: "Leave unsaved changes?",
    body: "Your changes to access and rules have not been saved. Leaving discards them.", action: "Discard changes" });
}

let vaultRevision = 0;
const vaultViews = new Map();
export const vaultEpoch = () => vaultRevision;
/// No host (its page couldn't be loaded): nothing of it to clear.
export function watchVault(host, change) { if (host) vaultViews.set(host, change); }
export function configurationVaultChanged(status) {
  vaultRevision++;
  for (const [host, change] of vaultViews) {
    if (!host.isConnected) vaultViews.delete(host);
    else try { Promise.resolve(change(status)).catch(() => {}); }
      catch { host.replaceChildren(); } // one that fails keeps nothing, and stops no other
  }
}
