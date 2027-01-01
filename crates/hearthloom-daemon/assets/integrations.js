import { loadError } from "/assets/supervision.js";
// Focused connection editors; the welcome flow reuses the exported painters.

import { paintChannels } from "/assets/channels.js";
import { watchVault, vaultEpoch, configurationRoute, heading, focusHeading, region } from "/assets/configuration.js";
import { mountIndex, connectionCatalog } from "/assets/integrations-index.js";
import { mountImport } from "/assets/integration-imports.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&#39;", "'": "&#39;" }[c]));

let api, apiPost, confirmDanger;
const ACTOR = "human:dashboard";

/* ————— agent access: who can read this record, and what they did —
   pure aggregation over records that already exist (keys, friend-key
   reads, quarantined proposals, Ask runs); docs/agent-surface.md is the
   contract this card makes visible. ————— */

async function paintAgentAccess(host) {
  const epoch = vaultEpoch();
  watchVault(host, () => { host.replaceChildren(); region(host, "API access & activity", () => paintAgentAccess(host)); });
  const vault = await api("/v1/vault");
  if (vault.locked) { host.innerHTML = `<p>Unlock the vault to see API access and activity.</p><a href="#/settings/keys">Manage API keys</a>`; return; }
  const [keys, accesses, quarantine] = await Promise.all([
    api("/v1/keys").catch(() => null),
    api("/v1/network/accesses").catch(() => null),
    api("/v1/quarantine").catch(() => null),
  ]);
  if (!keys || !accesses || !quarantine) { loadError(host, "API access & activity", () => paintAgentAccess(host)); return; }
  if (epoch !== vaultEpoch() || !host.isConnected) return;
  const active = (keys.keys || []).filter((k) => !k.revoked_at);
  const fmt = (ts) => ts ? esc(String(ts).slice(0, 16).replace("T", " ")) : "never";
  const keyRows = active.slice(0, 6).map((k) => `
    <div class="task-row meta" style="gap:var(--s2)">
      <b>${esc(k.name)}</b>
      <span class="statchip">${esc((Array.isArray(k.scopes) ? k.scopes : String(k.scopes || "").split(",")).join(" · "))}</span>
      <span>last used ${fmt(k.last_used_at)}</span>
    </div>`).join("");
  const pendingProposals = (quarantine?.pending || []).length;
  const recentReads = (accesses?.accesses || []).length;
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline">
        <b>Agent access</b>
        <span class="meta">agents read; humans write — enforcement lives at read time, not in this card</span>
      </div>
      ${active.length
        ? keyRows + (active.length > 6 ? `<div class="meta">…and ${active.length - 6} more</div>` : "")
        : `<div class="meta">no active API keys — remote agents can't reach this record at all</div>`}
      <div class="meta" style="margin-top:var(--s2)">
        ${pendingProposals
          ? `<a href="#/tend"><b>${pendingProposals}</b> agent-proposed memor${pendingProposals === 1 ? "y" : "ies"} awaiting your review</a> · `
          : "no agent proposals awaiting review · "}
        ${recentReads
          ? `${recentReads} recent friend-key read${recentReads === 1 ? "" : "s"} (<a href="#/network">network</a>) · `
          : ""}
        every Ask run is traced in its history, failures included
      </div>
      <p><a href="#/settings/keys">Manage API keys</a> · <a href="#/integrations/apps">Apps using Hearthloom</a></p>
      <p class="meta" style="margin-top:var(--s2)">The vault, each key's grants and the agent's current access filter every read. Connected apps can read only what you allow, and proposals wait for review. Full text: <code>docs/agent-surface.md</code>.
        Honest gap: loopback MCP reads aren't per-call logged — set
        <code>HEARTHLOOM_REQUIRE_KEYS=1</code> and per-agent keys if that matters to you.</p>
    </div>`;
}

/* ————— the AI provider (multi-provider, tiered) ————— */

const KEY_HINT = {
  anthropic: "sk-ant-…", openai: "sk-…", gemini: "AIza…", grok: "xai-…",
  custom: "optional",
};
// Models offered in each tier's dropdown (you can still type any id).
// The seed defaults stay where they are — these are choices, not changes.
const MODEL_CHOICES = {
  anthropic: ["claude-opus-4-8", "claude-opus-5-5", "claude-fable-5-1", "claude-sonnet-4-6",
    "claude-sonnet-5-5", "claude-haiku-4-5"],
  openai: ["gpt-5", "gpt-5-mini"],
  gemini: ["gemini-2.5-pro", "gemini-2.5-flash"],
  grok: ["grok-4", "grok-4-fast"],
};
// Effort only exists on the always-thinking generation.
const takesEffort = (model) => /opus-5|sonnet-5|fable|mythos/i.test(model || "");
const EFFORTS = ["", "low", "medium", "high", "xhigh", "max"];
const escAttr = (v) => String(v ?? "").replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

/// The wizard (#/welcome) reuses paintAnthropic/paintGmail/paintPair as
/// its own steps — call initHelpers first when mounting them without
/// mount() (which sets the module-level api/apiPost itself).
export function initHelpers(helpers) {
  api = helpers.api;
  apiPost = helpers.apiPost;
  if (helpers.confirmDanger) confirmDanger = helpers.confirmDanger;
}

export async function paintAnthropic(host) {
  const s = await api("/v1/integrations/anthropic").catch(() => null);
  if (!s) { loadError(host, "AI providers", () => paintAnthropic(host)); return; }
  const chip = s.active
    ? `<span class="statchip" style="color:var(--ok,#7a9e7e)">● connected</span>`
    : s.configured
      ? `<span class="statchip">○ key saved — restarting to load it</span>`
      : `<span class="statchip" style="color:var(--danger,#c25b4e)">◌ no key — thinking features off</span>`;
  const active = s.active_provider || "anthropic";
  const provOpts = (s.providers || [{ name: "anthropic" }]).map((p) =>
    `<option value="${p.name}" ${p.name === active ? "selected" : ""}>${p.name}${p.configured ? " ✓" : ""}</option>`).join("");
  const tierRow = (tier, label) => `
    <label class="meta" style="display:flex;gap:var(--s2);align-items:center">
      <span style="width:150px">${label}</span>
      <input id="ai-${tier}" value="${escAttr((s.models && s.models[tier]) || "")}" list="ai-model-choices"
        placeholder="${escAttr((s.defaults && s.defaults[tier]) || "")}" style="flex:1" spellcheck="false">
      <select id="ai-effort-${tier}" title="reasoning effort — only the newest models take one" hidden>
        ${EFFORTS.map((e) => `<option value="${e}" ${e === ((s.efforts && s.efforts[tier]) || "") ? "selected" : ""}>${
          e ? `effort: ${e}` : `effort: ${tier} (default)`}</option>`).join("")}</select>
    </label>`;
  // Per-tier routing: send ONE tier to a different provider (a local
  // model for Low, say). Collapsed unless a route is already set.
  const routes = s.routes || {};
  const anyRoute = ["low", "medium", "high"].some((t) => routes[t]?.provider);
  const routeRow = (tier, label) => {
    const r = routes[tier] || {};
    const opts = [`<option value="">same as above</option>`].concat(
      (s.providers || []).map((p) =>
        `<option value="${p.name}" ${p.name === r.provider ? "selected" : ""}>${p.name}</option>`)).join("");
    return `
    <label class="meta" style="display:flex;gap:var(--s2);align-items:center">
      <span style="width:150px">${label}</span>
      <select id="ai-route-${tier}">${opts}</select>
      <input id="ai-route-model-${tier}" value="${escAttr(r.model || "")}" placeholder="model id on that provider"
        style="flex:1" spellcheck="false" ${r.provider ? "" : "hidden"}>
    </label>`;
  };
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline"><h2>AI provider</h2> ${chip}</div>
      <p class="meta">Powers the thinking parts: Ask, digests, and idle-time understanding of new
        memories. One provider is active at a time; you can configure others and switch. Keys stay
        sealed on this machine (and, if you enable it, sync encrypted to your own peer).</p>
      <div class="searchbar" style="flex-wrap:wrap;gap:var(--s2)">
        <select id="ai-provider">${provOpts}</select>
        <input id="ai-key" type="password" placeholder="key (${KEY_HINT[active] || "…"}) — leave blank to keep" autocomplete="off" style="flex:1">
      </div>
      <div id="ai-custom" style="margin-top:var(--s2)" hidden>
        <input id="ai-base-url" value="${escAttr(s.base_url || "")}" placeholder="http://localhost:11434/v1"
          spellcheck="false" autocomplete="off" style="width:100%">
        <p class="meta">Any OpenAI-compatible endpoint — Ollama, LM Studio, vLLM, OpenRouter. The address
          stays on this machine (it is not synced to your peer), and it has no default models: name them below.</p>
      </div>
      <p class="meta" style="margin-top:var(--s2)"><b>Models per tier</b> — how you spend on this
        provider (blank = recommended default). Low = basic, Medium = real extraction, High = complex:</p>
      <datalist id="ai-model-choices"></datalist>
      <div style="display:flex;flex-direction:column;gap:var(--s1);margin:var(--s1) 0">
        ${tierRow("low", "Low")}
        ${tierRow("medium", "Medium")}
        ${tierRow("high", "High")}
      </div>
      <details id="ai-routes" ${anyRoute ? "open" : ""} style="margin:var(--s2) 0">
        <summary class="meta">Send one tier to a different provider (advanced)</summary>
        <p class="meta">For example Low → a local model while Medium and High stay on the provider above.
          Applies to this machine only.</p>
        <div style="display:flex;flex-direction:column;gap:var(--s1)">
          ${routeRow("low", "Low")}
          ${routeRow("medium", "Medium")}
          ${routeRow("high", "High")}
        </div>
      </details>
      <button class="btn" id="ai-save">save & restart</button>
      ${s.blocked ? `
        <div class="meta" style="margin-top:var(--s2); color:var(--danger,#c25b4e)">
          ⛔ <b>thinking is paused</b> — the provider refused with a billing/credentials
          problem. Fix it at the provider, then:
          <button class="btn" id="ai-resume">billing's fixed — resume</button>
        </div>` : ""}
      <p class="meta" id="ai-note" hidden></p>
    </div>`;
  const sel = host.querySelector("#ai-provider");
  const TIERS = ["low", "medium", "high"];
  const routeSel = (t) => host.querySelector(`#ai-route-${t}`);
  // The address field shows only while something actually uses it.
  const syncCustom = () => {
    const usesCustom = sel.value === "custom" || TIERS.some((t) => routeSel(t).value === "custom");
    host.querySelector("#ai-custom").hidden = !usesCustom;
    TIERS.forEach((t) => { host.querySelector(`#ai-route-model-${t}`).hidden = !routeSel(t).value; });
  };
  TIERS.forEach((t) => { routeSel(t).onchange = syncCustom; });
  syncCustom();
  // Offer this provider's models, and show the effort choice only on a
  // tier whose model actually takes one.
  const syncModels = () => {
    host.querySelector("#ai-model-choices").innerHTML =
      (MODEL_CHOICES[sel.value] || []).map((m) => `<option value="${m}">`).join("");
    TIERS.forEach((t) => {
      const input = host.querySelector(`#ai-${t}`);
      const model = input.value.trim() || input.placeholder;
      host.querySelector(`#ai-effort-${t}`).hidden = !(sel.value === "anthropic" && takesEffort(model));
    });
  };
  TIERS.forEach((t) => { host.querySelector(`#ai-${t}`).addEventListener("input", syncModels); });
  syncModels();
  sel.onchange = () => {
    host.querySelector("#ai-key").placeholder = `key (${KEY_HINT[sel.value] || "…"}) — leave blank to keep`;
    // switching provider: clear tier fields so its own defaults apply
    TIERS.forEach((t) => {
      const input = host.querySelector(`#ai-${t}`);
      input.value = "";
      input.placeholder = sel.value === active ? ((s.defaults && s.defaults[t]) || "") : "";
    });
    syncCustom();
    syncModels();
  };
  host.querySelector("#ai-resume")?.addEventListener("click", async () => {
    const note = host.querySelector("#ai-note");
    note.hidden = false;
    const res = await apiPost("/v1/integrations/llm-resume", {}).catch((e) => ({ error: e.message }));
    note.textContent = res?.error ? `✗ ${res.error}`
      : "✓ resumed — thinking passes pick the backlog back up from the next cycle";
  });
  host.querySelector("#ai-save").onclick = async () => {
    const note = host.querySelector("#ai-note");
    note.hidden = false; note.textContent = "validating with the provider…";
    const res = await apiPost("/v1/integrations/anthropic", {
      actor: ACTOR,
      provider: sel.value,
      key: host.querySelector("#ai-key").value.trim() || undefined,
      low: host.querySelector("#ai-low").value.trim(),
      medium: host.querySelector("#ai-medium").value.trim(),
      high: host.querySelector("#ai-high").value.trim(),
      base_url: host.querySelector("#ai-base-url").value.trim() || undefined,
      efforts: Object.fromEntries(TIERS.map((t) => {
        const pick = host.querySelector(`#ai-effort-${t}`);
        return [t, pick.hidden ? "" : pick.value];
      })),
      routes: Object.fromEntries(TIERS.map((t) => [t, {
        provider: routeSel(t).value,
        model: routeSel(t).value ? host.querySelector(`#ai-route-model-${t}`).value.trim() : "",
      }])),
    }).catch((e) => ({ error: e.message }));
    if (res?.error) { note.textContent = `✗ ${res.error}`; return; }
    note.textContent = `✓ ${res.note}`;
    setTimeout(() => location.reload(), 4000);
  };
}

/* ————— the embedding model (semantic search) ————— */

export async function paintEmbeddings(host) {
  const s = await api("/v1/integrations/embeddings").catch(() => null);
  if (!s) { loadError(host, "semantic search", () => paintEmbeddings(host)); return; }
  const chip = s.active
    ? `<span class="statchip" style="color:var(--ok,#7a9e7e)">● hybrid search on</span>`
    : s.present
      ? `<span class="statchip">○ installed — loads at next restart</span>`
      : `<span class="statchip" style="color:var(--ink-mute)">◌ not installed — search is text-only</span>`;
  const pct = s.total ? Math.min(100, Math.round((s.bytes / s.total) * 100)) : null;
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline"><h2>Semantic search</h2> ${chip}</div>
      <p class="meta">A small local embedding model (all-MiniLM, ~90MB) lets search find
        memories by <i>meaning</i>, not just words — and powers semantic pairing, merge
        suggestions, and opportunity spotting. It runs entirely on this machine; the one-time
        download comes from Hugging Face with your say-so. Without it everything still works,
        text-only.</p>
      ${s.active || s.present ? "" : s.downloading ? `
        <p class="meta">downloading… ${pct != null ? `<b>${pct}%</b> (${Math.round(s.bytes / 1e6)}MB of ${Math.round(s.total / 1e6)}MB)` : `${Math.round(s.bytes / 1e6)}MB so far`}</p>
        <div style="height:6px;border-radius:3px;background:var(--line,#333);overflow:hidden">
          <div style="height:100%;width:${pct ?? 5}%;background:var(--accent)"></div>
        </div>` : s.done ? `
        <p class="meta">✓ downloaded + validated — the node is restarting to load it…</p>` : `
        <div class="tend-actions">
          <button class="btn" id="emb-dl">download the model (~90MB, one time)</button>
        </div>
        ${s.error ? `<p class="meta" style="color:var(--danger,#c25b4e)">✗ last attempt: ${esc(s.error)} — the button retries.</p>` : ""}`}
      <p class="meta" id="emb-note" hidden></p>
    </div>`;
  host.querySelector("#emb-dl")?.addEventListener("click", async () => {
    const note = host.querySelector("#emb-note");
    note.hidden = false;
    note.textContent = "starting the download…";
    const res = await apiPost("/v1/integrations/embeddings", {}).catch((e) => ({ error: e.message }));
    if (res?.error) { note.textContent = `✗ ${res.error}`; return; }
    paintEmbeddings(host);
  });
  if (s.downloading || s.done) {
    setTimeout(async () => {
      if (!document.contains(host)) return;
      if (s.done) {
        // the daemon exits once the model validates; wait for it to return
        const h = await fetch("/health").catch(() => null);
        if (h?.ok) { window.location.reload(); return; }
      }
      paintEmbeddings(host);
    }, 1500);
  }
}

/* ————— HearthFS ————— */

async function paintHearthfs(host) {
  const s = await api("/v1/integrations/hearthfs").catch(() => null);
  if (!s) { loadError(host, "HearthFS", () => paintHearthfs(host)); return; }
  const dot = s.enabled && s.online
    ? `<span class="statchip" style="color:var(--ok,#7a9e7e)">● mounted</span>`
    : s.enabled
      ? `<span class="statchip">○ enabled, mount not up</span>`
      : `<span class="statchip" style="color:var(--ink-mute)">◌ disabled</span>`;
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline">
        <b>HearthFS</b> ${dot}
        ${s.agent_installed ? `<span class="meta">launch agent installed — the mount survives reboots</span>` : ""}
      </div>
      <p class="meta">A local-first <i>semantic filesystem</i>: point it at any folder and
        Ask/deep-query gains read handles over it (vsearch/vfetch) — results stay at origin
        until you explicitly promote one into the record. Optional; everything else works
        without it.</p>
      <div class="searchbar" style="flex-wrap:wrap">
        <input id="hfs-source" placeholder="folder to index — e.g. ~/Documents"
          value="${esc(s.source_dir || "")}" style="flex:2">
        <input id="hfs-port" placeholder="port" value="${esc(String(s.port || ""))}" style="flex:0.4">
        ${s.enabled
          ? `<button class="btn" id="hfs-disable">disable</button>
             <button class="btn btn-quiet" id="hfs-apply" title="re-enable with the new folder/port">apply changes</button>`
          : `<button class="btn" id="hfs-enable">enable</button>`}
      </div>
      ${!s.binary ? `<p class="meta">⚠ no hearthfs binary found — build it first
        (<code>cargo build --release</code> in the hearthfs repo), then enable.</p>` : ""}
      <details class="meta" style="margin-top:var(--s2)">
        <summary>details &amp; manual mount</summary>
        <div style="padding:var(--s2) 0">
          mountpoint: <code>${esc(s.mount)}</code><br>
          binary: <code>${esc(s.binary || "not found")}</code><br>
          ${s.manual_command ? `run by hand: <code>${esc(s.manual_command)}</code><br>` : ""}
          disable stops advertising it to Ask and unmounts; your files are never touched.
        </div>
      </details>
      <p class="meta" id="hfs-note" hidden></p>
    </div>`;
  const note = host.querySelector("#hfs-note");
  const act = async (action) => {
    note.hidden = false;
    note.textContent = action === "enable" ? "mounting… (first index can take a minute)" : "working…";
    const body = {
      actor: ACTOR, action,
      source_dir: host.querySelector("#hfs-source").value.trim() || undefined,
      port: parseInt(host.querySelector("#hfs-port").value, 10) || undefined,
    };
    const res = await apiPost("/v1/integrations/hearthfs", body).catch((e) => ({ error: e.message }));
    if (res?.error) { note.textContent = `✗ ${res.error}`; return; }
    paintHearthfs(host);
  };
  host.querySelector("#hfs-enable")?.addEventListener("click", () => act("enable"));
  host.querySelector("#hfs-apply")?.addEventListener("click", () => act("enable"));
  host.querySelector("#hfs-disable")?.addEventListener("click", () => act("disable"));
}

/* ————— Google Mail (live pull) ————— */

// The live watch's state, in plain words (gmail_watch.rs status_json).
function watchLine(w) {
  if (!w) return "";
  const when = (t) => {
    if (!t) return "";
    const d = new Date(t);
    return isNaN(d) ? "" : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  };
  const state = {
    watching: "● watching — new mail arrives within seconds",
    "catching up": "● catching up",
    starting: "◌ starting",
    off: "◌ the watch is off — new mail arrives with the six-hourly pass",
    "retrying after an error": "◌ retrying after an error",
  }[w.state] || `◌ ${w.state}`;
  const bits = [
    w.last_check ? `last checked ${esc(when(w.last_check))}` : "",
    w.last_new_mail ? `last new mail ${esc(when(w.last_new_mail))}` : "",
  ].filter(Boolean).join(" · ");
  return `<p class="meta"><b>${esc(state)}</b>${bits ? ` · ${bits}` : ""}${
    w.last_error ? `<br><span style="color:var(--accent)">${esc(w.last_error)}</span>` : ""}</p>`;
}

// The app-password steps, for the first mailbox and each one added.
function appPasswordSteps() {
  return `
        <details class="meta" style="margin:var(--s2) 0">
          <summary>How to get a Google app password</summary>
          <ol style="margin:var(--s2) 0 0 1.2em;padding:0">
            <li>Turn on <b>2-Step Verification</b> for the account if it isn't already
              (myaccount.google.com → Security). A Google Workspace address works the same
              way, as long as its admin allows 2-Step Verification (the default).</li>
            <li>Open <a href="https://myaccount.google.com/apppasswords" target="_blank"
              rel="noopener">myaccount.google.com/apppasswords</a> while signed in to that
              account (hidden from the menus, the direct link works), name it e.g.
              <code>hearthloom</code>, and create.</li>
            <li>Paste the 16-character code below — spaces are fine. It's stored sealed on
              this node and never synced anywhere.</li>
          </ol>
        </details>`;
}

// One connected mailbox (http.rs mailbox_json).
function mailboxBlock(mb, several) {
  const others = mb.also_watching || [];
  return `
      <div class="gm-box" data-mb="${esc(mb.id)}" style="${several ? "border-top:1px solid var(--line,#8883);padding-top:var(--s2);margin-top:var(--s2)" : ""}">
        ${several ? `<div class="task-row" style="align-items:baseline"><h2>${esc(mb.address)}</h2></div>` : ""}
        ${watchLine(mb.watch)}
        ${others.length ? `<p class="meta" style="color:var(--accent)">
          ${esc(others.join(", "))} ${others.length === 1 ? "is" : "are"} also watching this mailbox.
          One node per mailbox is enough — turn the watch off on the others.</p>` : ""}
        <div class="searchbar" style="flex-wrap:wrap; align-items:center">
          <label class="meta"><input type="checkbox" class="gm-watch" ${mb.watch?.enabled !== false ? "checked" : ""}>
            watch for new mail</label>
          <label class="meta">catch up every
            <input class="gm-every" type="number" min="1" max="60" value="${esc(mb.watch?.every_minutes ?? 5)}" style="width:4em"> min</label>
          <label class="meta" title="Embers you allowed to watch mail see matches from this mailbox only when this is on">
            <input type="checkbox" class="gm-embers" ${mb.embers ? "checked" : ""}> embers that watch mail see it</label>
          <button class="btn btn-quiet gm-disconnect">disconnect</button>
        </div>
        <div class="searchbar" style="flex-wrap:wrap; align-items:center">
          <label class="meta" style="flex:1">also yours here
            <input class="gm-aliases" value="${esc((mb.aliases || []).join(", "))}"
              placeholder="aliases that arrive in this mailbox, e.g. hello@your-company.example"
              style="width:100%" autocomplete="off"></label>
        </div>
      </div>`;
}

export async function paintGmail(host) {
  const s = await api("/v1/integrations/gmail").catch(() => null);
  if (!s) { loadError(host, "Gmail", () => paintGmail(host)); return; }
  const boxes = s.mailboxes || (s.configured ? [{
    id: "", address: s.user || "", watch: s.watch, aliases: [], embers: true,
    also_watching: s.also_watching || [], legacy: true,
  }] : []);
  const several = boxes.length > 1;
  const dot = boxes.length
    ? `<span class="statchip" style="color:var(--ok,#7a9e7e)">● ${several
        ? `${boxes.length} mailboxes connected`
        : `connected${boxes[0].address ? ` — ${esc(boxes[0].address)}` : ""}`}</span>`
    : `<span class="statchip" style="color:var(--ink-mute)">◌ not connected</span>`;
  const addForm = (first) => `
        ${appPasswordSteps(first)}
        <div class="searchbar" style="flex-wrap:wrap">
          <input id="gm-user" placeholder="${first ? "you@gmail.com" : "another address — e.g. you@your-company.example"}" style="flex:1.2" autocomplete="off">
          <input id="gm-pass" type="password" placeholder="app password" style="flex:1.2"
            autocomplete="off">
          <button class="btn" id="gm-connect">connect</button>
        </div>`;
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline"><h2>Live mail</h2> ${dot}</div>
      <p class="meta">New mail arrives within seconds; sent, personal and starred mail becomes memories. Existing Takeout imports are not duplicated.</p>
      <details><summary>Choosing mailboxes and a machine</summary><p>You can connect several Gmail or Google Workspace mailboxes. Connect them on one node, ideally the one that stays on.</p></details>
      ${boxes.map((mb) => mailboxBlock(mb, several)).join("")}
      ${boxes.length ? `
        <div class="searchbar" style="flex-wrap:wrap; align-items:center">
          <button class="btn btn-quiet" id="gm-pull">pull now</button>
        </div>
        ${s.mailboxes ? `<details class="meta" style="margin-top:var(--s2)">
          <summary><b>add another mailbox</b></summary>
          ${addForm(false)}
        </details>` : ""}` : addForm(true)}
      <p class="meta" id="gm-note" hidden></p>
    </div>`;
  const note = host.querySelector("#gm-note");
  const say = (msg) => { note.hidden = false; note.textContent = msg; };
  const post = async (payload) => {
    const res = await apiPost("/v1/integrations/gmail", { actor: ACTOR, ...payload })
      .catch((e) => ({ error: e.message }));
    if (res?.error) { say(`✗ ${res.error}`); return null; }
    return res;
  };
  host.querySelector("#gm-connect")?.addEventListener("click", async () => {
    say("checking the sign-in with Gmail…");
    const res = await post({
      user: host.querySelector("#gm-user").value.trim(),
      password: host.querySelector("#gm-pass").value,
    });
    if (!res) return;
    say(res.first === false && res.mailbox && !res.mailbox.embers
      ? "✓ connected — watching for new mail. Embers don't see this mailbox until you tick the box."
      : "✓ connected — watching for new mail; the first pull starts in a moment");
    paintGmail(host);
  });
  host.querySelectorAll(".gm-box").forEach((box) => {
    // the mailbox it's about (an older node takes no address)
    const address = box.dataset.mb || undefined;
    const save = async (payload) => { if (await post({ address, ...payload })) paintGmail(host); };
    box.querySelector(".gm-watch")?.addEventListener("change", (e) => save({ watch: e.target.checked }));
    box.querySelector(".gm-every")?.addEventListener("change", (e) => {
      const minutes = Number(e.target.value);
      if (minutes >= 1 && minutes <= 60) save({ every_minutes: minutes });
      else say("✗ catch up every 1 to 60 minutes");
    });
    box.querySelector(".gm-embers")?.addEventListener("change", (e) => save({ embers: e.target.checked }));
    box.querySelector(".gm-aliases")?.addEventListener("change", (e) => {
      const aliases = e.target.value.split(/[,\s]+/).map((a) => a.trim()).filter(Boolean);
      save({ aliases });
    });
    box.querySelector(".gm-disconnect")?.addEventListener("click", async () => {
      say("disconnecting…");
      if (await post({ address, disconnect: true })) paintGmail(host);
    });
  });
  host.querySelector("#gm-pull")?.addEventListener("click", async () => {
    const btn = host.querySelector("#gm-pull");
    btn.disabled = true; btn.innerHTML = `<span class="spinner"></span> pulling…`;
    // The run endpoint is fire-and-forget (the pass runs detached);
    // poll the card status until last_ran_at moves, then repaint.
    const before = s.last_ran_at || "";
    const res = await apiPost("/v1/settings/automations/gmail_pull/run", {})
      .catch((e) => ({ error: e.message }));
    if (res?.error) {
      btn.disabled = false; btn.textContent = "pull now";
      say(`✗ ${res.error}`); return;
    }
    say("pull running — the result lands in Monitoring; big backfills take a few minutes…");
    const poll = setInterval(async () => {
      if (!document.contains(btn)) { clearInterval(poll); return; }
      const now = await api("/v1/integrations/gmail").catch(() => null);
      if (!now) {
        clearInterval(poll);
        loadError(host.querySelector("#gm-note"), "Gmail pull status", () => paintGmail(host));
        return;
      }
      if ((now.last_ran_at || "") !== before) {
        clearInterval(poll);
        paintGmail(host);
      }
    }, 5000);
  });
}

/* ————— pair a device (QR) ————— */

/// Load the vendored QR encoder once (classic script → window.qrcode).
function loadQr() {
  if (window.qrcode) return Promise.resolve();
  return new Promise((ok, err) => {
    const s = document.createElement("script");
    s.src = "/assets/qrcode.js";
    s.onload = ok; s.onerror = err;
    document.head.append(s);
  });
}

/// `visitRule` adds the phone's calendar setting (the Integrations page
/// passes it; the wizard's pairing step stays lean).
/* Google Calendar, free/busy only (0.5.95): the owner's own Google Cloud
   Desktop-app client, a sign-in finished by pasting the address the browser
   lands on (works on a node with no browser), working hours, free windows. */
export async function paintCalendar(host) {
  const s = await api("/v1/calendar").catch(() => null);
  if (!s) { loadError(host, "Google Calendar", () => paintCalendar(host)); return; }
  const drafts = await api("/v1/mail/drafts?limit=1").catch(() => null);
  const elsewhere = drafts?.drafter?.writer && !drafts.drafter.writer_is_me ? drafts.drafter.writer : null;
  const dot = s.connected
    ? `<span class="statchip" style="color:var(--ok,#7a9e7e)">● connected${s.account ? ` — ${esc(s.account)}` : ""}</span>`
    : `<span class="statchip" style="color:var(--ink-mute)">◌ not connected</span>`;
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline"><h2>Calendar availability</h2> ${dot}</div>
      <p class="meta">Lets reply drafts that settle a time offer times you're actually free. It sees
        only your busy times and calendar names, never event details.
        ${elsewhere ? `<b>Connect it on ${esc(elsewhere)}</b>, where your drafts are written.` : ""}</p>
      ${s.connected ? `
        <p class="meta">working hours: ${esc((s.days || []).join(", "))} · ${esc(s.hours)}
          ${s.time_zone ? `· ${esc(s.time_zone)}` : ""} · ${esc(s.notice_hours)}h notice
          (<code>hearthloom calendar hours</code> changes them)</p>
        <div id="cal-free" class="meta">…</div>
        <p class="meta">${s.link ? `scheduling link offered in drafts: <a href="${esc(s.link)}" target="_blank" rel="noopener">${esc(s.link)}</a>`
          : `add your scheduling page (Calendly, Cal.com, Google appointments) with <code>hearthloom calendar link https://…</code>`}</p>
        <div class="searchbar"><button class="btn btn-quiet" id="cal-disconnect">disconnect</button>
          <button class="btn btn-quiet" id="cal-reset">forget the client</button></div>`
      : !s.client ? `
        <details class="meta" style="margin:var(--s2) 0">
          <summary>How to create a Google Calendar client</summary>
          <ol style="margin:var(--s2) 0 0 1.2em;padding:0">
            <li>At <a href="https://console.cloud.google.com" target="_blank" rel="noopener">console.cloud.google.com</a>,
              create a project and enable the <b>Google Calendar API</b>.</li>
            <li>Google Auth Platform → Branding: an app name and your email; Audience: <b>External</b>,
              then <b>Publish app</b> (in "Testing", Google signs you out every 7 days).</li>
            <li>Clients → Create client → <b>Desktop app</b>. Choose the JSON file Google lets you
              download, or paste its ID and secret (or the whole JSON) here. They're checked with
              Google, then stored sealed on this node.</li>
          </ol>
        </details>
        <div class="searchbar" style="flex-wrap:wrap">
          <label class="btn">choose the JSON file
            <input id="cal-file" type="file" accept=".json,application/json" hidden></label>
          <span class="meta">or</span>
          <input id="cal-id" placeholder="client ID (….apps.googleusercontent.com)" style="flex:2" autocomplete="off">
          <input id="cal-secret" type="password" placeholder="secret, or the whole JSON" style="flex:1" autocomplete="off">
          <button class="btn" id="cal-save">save</button>
        </div>` : `
        <div class="searchbar" style="flex-wrap:wrap">
          <button class="btn" id="cal-connect">connect</button>
          <span class="meta">${s.client_source === "hosted" ? "through Hearthlaunch — you come back here when it's done"
            : s.client_source === "shared" ? "with Hearthloom's Google client"
            : `client ${esc(s.client_id || "")}`}</span>
          ${s.client_source === "own" ? `<button class="btn btn-quiet" id="cal-reset">use a different client</button>` : ""}
        </div>
        ${s.sign_in_error ? `<p class="meta">last sign-in: ${esc(s.sign_in_error)}</p>` : ""}
        <div id="cal-finish" hidden>
          <p class="meta">If sign-in ends on a page that cannot load (127.0.0.1:…), copy its whole address here. Sign-in on this machine finishes automatically.</p>
          <div class="searchbar">
            <input id="cal-landing" placeholder="http://127.0.0.1:43279/hearthloom-calendar?…" style="flex:1" autocomplete="off">
            <button class="btn" id="cal-done">finish</button>
          </div>
        </div>`}
      <div id="cal-drafter"></div>
      <p class="meta" id="cal-note" hidden></p>
    </div>`;
  const note = host.querySelector("#cal-note");
  const say = (msg) => { note.hidden = false; note.textContent = msg; };
  if (!drafts) loadError(host.querySelector("#cal-drafter"), "calendar draft location", () => paintCalendar(host));
  // the daemon finds the ID and secret in the JSON and checks them with Google
  const saveClient = async (client_id, client_secret) => {
    say("checking it with Google…");
    try {
      await apiPost("/v1/calendar/client", { client_id, client_secret });
      paintCalendar(host);
    } catch (e) { say(e.message); }
  };
  host.querySelector("#cal-save")?.addEventListener("click", () => saveClient(
    host.querySelector("#cal-id").value.trim(), host.querySelector("#cal-secret").value.trim()));
  host.querySelector("#cal-file")?.addEventListener("change", async (ev) => {
    const f = ev.target.files?.[0];
    if (f) saveClient("", await f.text());
  });
  host.querySelector("#cal-reset")?.addEventListener("click", async () => {
    if (s.connected && !(await confirmDanger({
      title: "Forget the Google client?",
      body: "This node forgets the client and its sign-in. Drafts stop offering free times until you set it up and connect again.",
      action: "forget it",
    }))) return;
    try { await apiPost("/v1/calendar/reset", {}); paintCalendar(host); } catch (e) { say(e.message); }
  });
  host.querySelector("#cal-connect")?.addEventListener("click", async () => {
    try {
      const res = await apiPost("/v1/calendar/connect", {});
      // through Hearthlaunch: Google sends this tab back to the dashboard
      if (res.mode === "relay") { location.assign(res.url); return; }
      window.open(res.url, "_blank", "noopener,noreferrer");
      host.querySelector("#cal-finish").hidden = false;
      // the loopback listener may finish it: watch for that
      const watch = setInterval(async () => {
        const now = await api("/v1/calendar").catch(() => null);
        if (!host.isConnected) { clearInterval(watch); return; }
        if (!now) { clearInterval(watch); note.hidden = false; loadError(note, "calendar sign-in status", () => paintCalendar(host)); return; }
        if (!now.pending) { clearInterval(watch); paintCalendar(host); }
      }, 2000);
      setTimeout(() => clearInterval(watch), 15 * 60 * 1000);
      say("Sign in with the Google account whose calendar you use" +
        (res.account_hint ? ` (Google suggests ${res.account_hint}, the Gmail this node reads)` : "") +
        ". If no tab opened, open this address yourself: " + res.url);
    } catch (e) { say(e.message); }
  });
  host.querySelector("#cal-done")?.addEventListener("click", async () => {
    say("finishing with Google…");
    try {
      await apiPost("/v1/calendar/connect/finish", { landing: host.querySelector("#cal-landing").value.trim() });
      paintCalendar(host);
    } catch (e) { say(e.message); }
  });
  host.querySelector("#cal-disconnect")?.addEventListener("click", async () => {
    try { await apiPost("/v1/calendar/disconnect", {}); paintCalendar(host); } catch (e) { say(e.message); }
  });
  const free = host.querySelector("#cal-free");
  if (free) {
    const readFree = () => api("/v1/calendar/free?days=7").then((r) => {
      free.innerHTML = `free this week (${esc(r.time_zone)}):<br>` +
        ((r.lines || []).map((l) => esc(l)).join("<br>") || "nothing of 30 minutes or more");
    }).catch(() => loadError(free, "calendar availability", readFree));
    watchVault(free, () => { free.replaceChildren(); readFree(); });
    readFree();
  }
}

export function paintPair(host, { visitRule = false } = {}) {
  host.innerHTML = `
    <div class="card">
      <div class="task-row" style="align-items:baseline"><h2>Pair a device</h2>
        <span class="meta">phone / tablet → this brain, one scan</span></div>
      <p class="meta">Mints a device token (read + ingest + notify — it can stream
        health and photo locations but never write or administer) and shows it as
        a QR the Hearthloom app can scan. Revocable any time under API Keys.</p>
      <div class="searchbar"><button class="btn" id="pair-mint">show pairing code</button></div>
      <div id="pair-out" hidden style="margin-top:var(--s2)"></div>
      ${visitRule ? `<div id="pair-rule" style="margin-top:var(--s3)"></div>` : ""}
    </div>`;
  if (visitRule) region(host.querySelector("#pair-rule"), "calendar visit setting", () => paintVisitRule(host));
  host.querySelector("#pair-mint").addEventListener("click", async () => {
    const out = host.querySelector("#pair-out");
    out.hidden = false;
    out.innerHTML = `<p class="meta">minting…</p>`;
    try {
      await loadQr();
      const res = await apiPost("/v1/keys", {
        actor: ACTOR,
        name: `paired device (QR ${new Date().toISOString().slice(0, 10)})`,
        scopes: ["read", "ingest", "notify"],
        expires_at: null,
      });
      const secret = res?.secret;
      if (!secret) throw new Error(res?.error || "key mint failed");
      const payload = `hearthloom://pair?url=${encodeURIComponent(location.origin)}&pat=${encodeURIComponent(secret)}`;
      const qr = window.qrcode(0, "M");
      qr.addData(payload);
      qr.make();
      // White quiet-zone box so the code scans in the dark theme too.
      out.innerHTML = `
        <div style="display:inline-block;background:#fff;padding:12px;border-radius:8px">
          ${qr.createSvgTag({ cellSize: 4, margin: 0 })}
        </div>
        <p class="meta">Scan from the Hearthloom app's connect screen (or paste the
          token by hand: <code style="user-select:all">${esc(secret)}</code>).
          This token is shown ONCE — it lives only in this box and on the device
          that scans it. Done pairing? You can leave this page; unused tokens can
          be revoked under <a href="#/apikeys">API Keys</a>.</p>`;
    } catch (e) {
      out.innerHTML = `<p class="meta">✗ ${esc(e.message || String(e))}</p>`;
    }
  });
}

/// The visit pass's calendar setting. It sits on the phone's card because
/// the phone's calendar is the feed that places events on the map (an
/// .ics import makes no visits). Stored on visits_finalize's settings row;
/// it syncs to your other node, and applies to visits made from then on.
async function paintVisitRule(host) {
  const settings = await api("/v1/settings/automations");
  const row = (settings?.automations || []).find((a) => a.key === "visits_finalize");
  const region = host.querySelector("#pair-rule");
  if (!region?.isConnected) return;
  if (typeof row?.calendar_alone !== "boolean") {
    region.innerHTML = "<p>This node does not support the calendar visit setting yet.</p>";
    return;
  }
  region.innerHTML = `<label class="config-check"><input type="checkbox" id="pair-calendar-alone">
    Count a calendar event on its own as a visit</label>
    <p class="meta">Off, a visit needs your phone or a photo to confirm you were there. On, any event with an address becomes a visit, including invites other people send.</p>
    <p class="meta" id="pair-rule-note" hidden></p>`;
  const box = host.querySelector("#pair-calendar-alone");
  const note = host.querySelector("#pair-rule-note");
  box.checked = row.calendar_alone;
  host.querySelector("#pair-rule").hidden = false;
  box.addEventListener("change", async () => {
    const want = box.checked;
    box.disabled = true;
    try {
      const saved = await apiPost("/v1/settings/automations",
        { key: "visits_finalize", calendar_alone: want });
      box.checked = !!saved.calendar_alone;
      note.textContent = `✓ ${box.checked ? "on" : "off"} — applies to visits made from now on`;
    } catch (e) {
      box.checked = !want;
      note.textContent = `✗ not saved: ${e.message || e}`;
    }
    note.hidden = false;
    box.disabled = false;
  });
}

async function paintVehicles(host) {
  if (!host) return;
  const res = await api("/v1/vehicles").catch(() => null);
  if (!res) { loadError(host, "cars", () => paintVehicles(host)); return; }
  const cars = res.vehicles || [];
  if (!cars.length) { host.innerHTML = `<p>No cars connected yet. Cars supplied by an ember appear here.</p><a href="#/integrations/embers">Find an ember</a>`; return; }
  const opt = (v, label, cur) => `<option value="${escAttr(v)}"${v === cur ? " selected" : ""}>${esc(label)}</option>`;
  host.innerHTML = `
    <h2 class="section-title" style="margin-top:var(--s4)">your cars
      <span class="meta" style="font-weight:400">— whose drive was it?</span></h2>
    ${cars.map((c) => {
      const driverKind = c.aboard_driver === "me" || c.aboard_driver === "unknown" ? c.aboard_driver : "person";
      return `
      <div class="card" data-vehicle="${escAttr(c.vehicle)}">
        <p><b>${esc(c.name || "your car")}</b>
          ${c.descriptor?.model && c.descriptor.model !== c.name
            ? `<span class="meta">${esc(c.descriptor.model)}</span>` : ""}</p>
        <p class="meta">A drive becomes yours when your phone was in a vehicle at the same time; when your
          phone was somewhere else, it's someone else's. If you don't run the phone app, the setting below decides.</p>
        <div class="veh-grid" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:var(--s2)">
          <label class="meta">whose drives are these?
            <select class="veh-attr" style="width:100%">
              ${opt("phone", "decide from my phone (recommended)", c.attribution)}
              ${opt("always_me", "always mine", c.attribution)}
              ${opt("never_me", "never mine (someone else's car)", c.attribution)}
            </select></label>
          <label class="meta">when I'm in the car, who drives?
            <select class="veh-driver-kind" style="width:100%">
              ${opt("me", "I do", driverKind)}
              ${opt("person", "someone else…", driverKind)}
              ${opt("unknown", "it varies", driverKind)}
            </select>
            <input class="veh-driver-name" placeholder="their name" style="width:100%;margin-top:4px"
              value="${driverKind === "person" ? escAttr(c.aboard_driver) : ""}" ${driverKind === "person" ? "" : "hidden"}></label>
          <label class="meta">other people who drive it
            <input class="veh-household" placeholder="names, comma-separated" style="width:100%"
              value="${escAttr((c.household || []).join(", "))}"></label>
          <label class="meta">drives that aren't yours are filed as
            <select class="veh-scope" style="width:100%">
              ${["family", "personal", "private", "work", "health"].map((sc) => opt(sc, sc, c.others_scope)).join("")}
            </select></label>
        </div>
        <label class="meta" style="display:block;margin-top:var(--s2)">
          <input type="checkbox" class="veh-ask" ${c.ask ? "checked" : ""}>
          ask me on Tend when it can't tell (at most 3 a week)</label>
        <div class="tend-actions"><button class="btn veh-save">save</button>
          <span class="meta veh-msg"></span></div>
      </div>`;
    }).join("")}`;
  host.querySelectorAll("[data-vehicle]").forEach((card) => {
    const kind = card.querySelector(".veh-driver-kind");
    const name = card.querySelector(".veh-driver-name");
    kind.onchange = () => { name.hidden = kind.value !== "person"; if (!name.hidden) name.focus(); };
    card.querySelector(".veh-save").onclick = async () => {
      const msg = card.querySelector(".veh-msg");
      const driver = kind.value === "person" ? name.value.trim() : kind.value;
      if (!driver) { msg.textContent = "who drives? add a name"; return; }
      msg.textContent = "saving…";
      try {
        await apiPost(`/v1/vehicles/${encodeURIComponent(card.dataset.vehicle)}`, {
          attribution: card.querySelector(".veh-attr").value,
          aboard_driver: driver,
          household: card.querySelector(".veh-household").value.split(",").map((x) => x.trim()).filter(Boolean),
          others_scope: card.querySelector(".veh-scope").value,
          ask: card.querySelector(".veh-ask").checked,
        });
        msg.textContent = "✓ saved — past drives are being re-checked";
      } catch (e) {
        msg.textContent = e.message;
      }
    };
  });
}

async function paintPlugins(host) {
  const [data, reg, peer] = await Promise.all([
    api("/v1/plugins").catch(() => null),
    api("/v1/plugins/registry/index").catch(() => null),
    api("/v1/plugins/peer").catch(() => null),
  ]);
  if (!data) { loadError(host, "installed embers", () => paintPlugins(host)); return; }
  const plugins = data.plugins || [];
  const available = (reg?.embers || []).filter(
    (e) => !plugins.some((p) => p.name === e.name));
  const SCOPE_WORDS = {
    read: "read your memories (never private ones)",
    ingest: "add memories",
    notify: "send you notifications",
    "mail.watch": "watch your mail for what it asks (sender, subject and the start of the text, unless you change that) — never private mail",
    "mail.draft": "leave reply drafts in your Gmail Drafts for mail its watches matched — never sends",
  };
  const scopeChips = (scopes) =>
    (scopes || []).map((s) => `<span class="chip" title="${esc(SCOPE_WORDS[s] || s)}">${esc(s)}</span>`).join(" ") || "<span class='meta'>no access</span>";
  const semverGt = (a, b) => {
    const pa = String(a || "").replace(/^v/, "").split(/[.\-+]/).map((n) => Number(n) || 0);
    const pb = String(b || "").replace(/^v/, "").split(/[.\-+]/).map((n) => Number(n) || 0);
    for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
      if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) > (pb[i] || 0);
    }
    return false;
  };
  const latestOf = (name) => (reg?.embers || []).find((e) => e.name === name)?.latestVersion;
  const runnerLine = (p) => {
    if (!p.enabled || !p.runner?.node) return "";
    const here = p.running;
    return `<span class="chip">${here ? "running here" : p.runner.node.startsWith("cloud")
      ? "runs on your always-on node" : `runs on ${esc(p.runner.node.split(":")[1] || p.runner.node)}`}</span>`;
  };

  const installedCards = plugins.map((p) => {
    const latest = latestOf(p.name);
    // a pinned ember stays where it is (`hearthloom ember unpin` lets it move)
    const updatable = latest && semverGt(latest, p.version) && !p.pinned;
    return `
      <div class="card" data-plugin="${esc(p.name)}">
        <h3 class="imp-name">${esc(p.name)}
          <span class="chip" style="float:right">${p.enabled ? (p.running ? "running" : "on") : "off"}</span></h3>
        <p class="imp-what">${esc(p.manifest?.description || "")}</p>
        <p class="meta">can see: ${scopeChips(p.granted_scopes)} ${runnerLine(p)}
          ${updatable ? `<span class="chip" style="color:var(--accent)">update available</span>` : ""}${
            p.pinned ? `<span class="chip" title="hearthloom ember unpin ${esc(p.name)} lets it be updated">pinned</span>` : ""}</p>
        <div class="tend-actions">
          ${Array.isArray(p.manifest?.config) && p.manifest.config.length && p.enabled
            ? `<button class="btn btn-quiet plg-config">configure…</button>` : ""}
          ${((window.__pluginUi?.card) || []).filter((c) => c.plugin === p.name && p.enabled)
            .map((c) => `<a class="btn btn-quiet" href="#/plugin/${esc(c.plugin)}/${esc(c.page)}">${esc(c.label)} →</a>`).join("")}
          ${updatable ? `<button class="btn plg-update" data-version="${esc(latest)}">update to ${esc(latest)}</button>` : ""}
          <button class="btn btn-quiet plg-toggle" data-enabled="${p.enabled ? 1 : 0}">${p.enabled ? "turn off" : "turn on"}</button>
          <button class="btn btn-quiet plg-uninstall">remove\u2026</button>
        </div>
      </div>`;
  }).join("");

  const availCard = (e) => `
    <div class="card" data-avail="${esc(e.name)}">
      <h3 class="imp-name">${esc(e.displayName || e.name)}
        <span class="meta" style="float:right">${esc(e.latestVersion || "")}</span></h3>
      <p class="imp-what">${esc(e.description || "")}</p>
      <p class="meta">by ${esc(e.publisher || "?")}</p>
      <div class="tend-actions"><button class="btn plg-get">add to your hearth</button></div>
    </div>`;

  host.innerHTML = `
    ${plugins.length ? installedCards
      : `<p class="meta">No embers yet \u2014 they're optional companions (a screen-time
         tracker, new charts, new sources) you can add below.</p>`}
    ${(() => {
      if (!peer?.paired) return "";
      const local = new Set(plugins.map((p) => p.name));
      if (peer.plugins === null) return `<p class="meta">your other node is paired but unreachable right now \u2014 its embers will show here when it answers.</p>`;
      const remote = (peer.plugins || []).filter((e) => !local.has(e.name));
      if (!remote.length) return "";
      const why = (e) =>
        e.placement === "local" ? "it reads that machine, so it runs (and is managed) only there"
        : e.placement === "cloud" ? "it belongs on the always-on node"
        : "manage it from that node";
      return `<h2 class="section-title" style="margin-top:var(--s3);font-size:0.95em">on your other node</h2>` +
        remote.map((e) => `
          <div class="card" style="opacity:.85">
            <h3 class="imp-name">${esc(e.name)} <span class="meta">v${esc(e.version)}</span>
              <span class="chip" style="float:right">${e.running ? "running there" : e.enabled ? "on there" : "off there"}</span></h3>
            <p class="imp-what">${esc(e.description || "")}</p>
            <p class="meta">installed on your other node \u2014 ${why(e)}.${
              e.sync === "mirror" ? " The memories it records sync here either way; its own stored data reaches only nodes where it's installed." : ""}</p>
          </div>`).join("");
    })()}
    <div id="ember-peer-error"></div><div id="ember-catalog-error"></div>
    <details class="ember-catalog"><summary>Add an ember</summary>
    ${available.length || reg ? `<h2 class="section-title" style="margin-top:var(--s3);font-size:0.95em">available from the hearth</h2>
      <div class="searchbar"><input id="plg-search" placeholder="search for more\u2026" style="flex:1"></div>
      <div id="plg-gallery">${available.map(availCard).join("") ||
        "<p class='meta'>nothing new right now \u2014 more embers appear here as they're published.</p>"}</div>`
      : `<p class="meta">couldn't reach the ember registry just now.</p>`}
    <details class="meta" style="margin-top:var(--s3)"><summary>install one you built yourself</summary>
      <div class="card" style="margin-top:var(--s2)">
        <p class="imp-what">Point at a folder (with <code>hearthember.json</code>) or upload a zip.
          You'll review what it can see before anything is granted.
          <b>Unreviewed \u2014 installing means you trust its author with your machine.</b></p>
        <div class="searchbar" style="flex-wrap:wrap">
          <input id="plg-path" placeholder="/path/to/ember-folder" style="flex:2;min-width:220px">
          <button class="btn" id="plg-inspect">review\u2026</button>
          <label class="btn btn-quiet" style="cursor:pointer">upload zip
            <input type="file" id="plg-zip" accept=".zip" hidden></label>
        </div>
      </div>
    </details>
    </details>
    <div id="plg-review" hidden></div>
    <p class="meta" id="plg-msg"></p>`;
  if (!reg) loadError(host.querySelector("#ember-catalog-error"), "ember catalog", () => paintPlugins(host));
  if (!peer) loadError(host.querySelector("#ember-peer-error"), "embers on the other node", () => paintPlugins(host));

  const msg = host.querySelector("#plg-msg");
  const review = host.querySelector("#plg-review");
  // segment-wise "current satisfies >=req" check for the host gate
  const hostOk = (req) => {
    if (!req) return true;
    const cur = window.__version || "0.0.0";
    const p = (v) => String(v).replace(/^v/, "").split(/[.\-+]/).map((n) => Number(n) || 0);
    const need = p(req.replace(/^[><=]+/, "")), have = p(cur);
    for (let i = 0; i < 3; i++) { if ((have[i]||0) !== (need[i]||0)) return (have[i]||0) > (need[i]||0); }
    return true;
  };
  // What an upgrade changes against the installed version: the node's own
  // comparison (plugins::changes), the same one the CLI shows. What needs
  // review — a program where none ran, new public files — is said plainly
  // above the button; the click is the owner's OK.
  const changesBlock = (c) => {
    if (!c || !c.upgrade) return "";
    const rows = [];
    const list = (items, what) => {
      if ((items || []).length) rows.push(`${what}: ${items.map((x) => `<code>${esc(x)}</code>`).join(", ")}`);
    };
    list(c.scopes_added, "<b>asks for what it doesn't hold now</b>");
    list(c.scopes_removed, "no longer asks for");
    list(c.publish_added, "<b>new files anyone can read</b>");
    list(c.publish_removed, "no longer publishes");
    list(c.pages_added, "new dashboard pages");
    list(c.pages_removed, "pages removed");
    list(c.contributions_added, "new recipes or skills");
    list(c.contributions_removed, "recipes or skills gone");
    if (c.new_program) rows.push("<b>it now starts a program on this machine</b>");
    if (c.program_removed) rows.push("it no longer starts a program here");
    const review = (c.needs_review || []).length
      ? `<p class="meta"><b>Needs your OK:</b> ${c.needs_review.map(esc).join("; ")}.</p>` : "";
    const diffs = (c.contributions_changed || []).map((d) => `<details class="meta"><summary>text changed in
      <code>${esc(d.item)}</code>${d.adopted ? " — you adopted the old text, so it isn't adopted any more" : ""}</summary>
      <pre>${esc((d.diff || []).join("\n"))}</pre></details>`).join("");
    return `<p class="meta">changes from the installed version: ${
      rows.length ? rows.join(" \u00b7 ") : "nothing it may do or show changes"}</p>${diffs}${review}`;
  };
  // What a package brings besides a program (0.5.102): its recipes and
  // skills, text in full — none reaches an agent until you adopt it.
  const contributionsBlock = (items) => (items || []).length ? `<p class="meta">it brings
      ${items.length} recipe${items.length > 1 ? "s and skills" : " or skill"} — none reaches an agent until you
      adopt it on the Agents page:</p>${items.map((i) => `<details class="meta"><summary>${esc(i.kind)}
      <b>${esc(i.title)}</b> <code>${esc(i.item)}</code>${i.hidden
        ? ` · <b>${i.hidden} character${i.hidden > 1 ? "s" : ""} you couldn't see</b>, marked ⟦U+…⟧` : ""}</summary><pre>${esc(i.body)}</pre></details>`).join("")}` : "";
  const approveAndInstall = (info, path) => {
    // the human gate: what it can see, then one deliberate click
    const scopes = info.scopes || info.requested_scopes || [];
    const req = info.requires_host;
    review.hidden = false;
    if (req && !hostOk(req)) {
      review.innerHTML = `<div class="card">
        <p class="meta"><b>${esc(info.name)}</b> v${esc(info.version)} needs hearthloom ${esc(req)},
          but this node is v${esc(window.__version || "?")}.</p>
        <div class="tend-actions">
          <a class="btn" href="#/upgrade">upgrade hearthloom first →</a>
          <button class="btn btn-quiet" id="plg-cancel">cancel</button>
        </div></div>`;
      review.querySelector("#plg-cancel").onclick = () => { review.hidden = true; };
      return;
    }
    review.innerHTML = `<div class="card">
      <p class="meta"><b>${esc(info.name)}</b> v${esc(info.version)}
        ${info.publisher ? `by ${esc(info.publisher)}` : ""} ${
        info.review === "human" ? "\u00b7 \u2713 reviewed by a person at the registry"
          : info.reviewed ? "\u00b7 \u2713 approved by the registry" : "\u00b7 <b>not approved by the registry</b>"}</p>
      ${info.registry_note ? `<p class="meta">\u26a0 ${esc(info.registry_note)}</p>` : ""}
      <p class="meta">it will be able to: ${scopeChips(scopes)}</p>
      ${scopes.includes("mail.watch") ? `<p class="meta">With <b>mail.watch</b> it sees the mail its watches match: who sent it, the subject and the first 300 characters, unless you change that (<code>hearthloom mail embers</code>). Private mail never reaches it.</p>` : ""}
      ${scopes.includes("mail.draft") ? `<p class="meta">With <b>mail.draft</b> it can leave a reply in your Gmail Drafts to mail its watches matched, to the sender only, up to 20 a day. Nothing is sent: you review and send it yourself.</p>` : ""}
      ${changesBlock(info.changes)}
      ${contributionsBlock(info.contributions)}
      ${(info.publishes || []).length ? `<p class="meta">it will publish ${
        info.publishes.length === 1 ? "this file" : "these files"} openly at your address (anyone can read ${
        info.publishes.length === 1 ? "it" : "them"}): ${
        info.publishes.map((p) => `<code>${esc(p)}</code>`).join(", ")}</p>` : ""}
      <div class="tend-actions">
        <button class="btn" id="plg-approve">${info.changes?.upgrade ? "allow &amp; update" : "allow &amp; add"}</button>
        <button class="btn btn-quiet" id="plg-cancel">cancel</button>
      </div></div>`;
    review.querySelector("#plg-cancel").onclick = () => { review.hidden = true; };
    review.querySelector("#plg-approve").onclick = async () => {
      msg.textContent = "adding\u2026";
      try {
        const res = await apiPost("/v1/plugins/install", { path, scopes });
        msg.textContent = `\u2713 added ${res.installed} \u2014 reloading for its pages\u2026`;
        setTimeout(() => window.location.reload(), 900);
      } catch (e) {
        msg.textContent = `couldn't add it: ${e.message}`;
      }
    };
  };

  const wireGets = (root) => {
    root.querySelectorAll(".card[data-avail] .plg-get").forEach((btn) => {
      btn.onclick = async () => {
        const name = btn.closest(".card").dataset.avail;
        msg.textContent = `fetching ${name} (checking its signature)\u2026`;
        try {
          const staged = await apiPost("/v1/plugins/registry/stage", { name });
          msg.textContent = "";
          approveAndInstall(staged, staged.path);
        } catch (e) {
          msg.textContent = e.message;
        }
      };
    });
  };
  wireGets(host);

  const searchEl = host.querySelector("#plg-search");
  if (searchEl) {
    let t;
    searchEl.oninput = () => {
      clearTimeout(t);
      t = setTimeout(async () => {
        const res = await api(`/v1/plugins/registry/index?q=${encodeURIComponent(searchEl.value)}`).catch(() => null);
        const gallery = host.querySelector("#plg-gallery");
        if (!gallery) return;
        if (!res) { loadError(gallery, "ember search", () => searchEl.oninput()); return; }
        const names = new Set(plugins.map((p) => p.name));
        gallery.innerHTML = (res.embers || []).filter((e) => !names.has(e.name))
          .map(availCard).join("") || "<p class='meta'>nothing matched.</p>";
        wireGets(gallery);
      }, 350);
    };
  }

  // sideload flow (the details block)
  host.querySelector("#plg-inspect").onclick = async () => {
    const path = host.querySelector("#plg-path").value.trim();
    if (!path) return;
    msg.textContent = "";
    try {
      const info = await api(`/v1/plugins/inspect?path=${encodeURIComponent(path)}`);
      approveAndInstall(info, path);
    } catch (e) {
      msg.textContent = e.message;
    }
  };
  host.querySelector("#plg-zip").onchange = async (ev) => {
    const file = ev.target.files?.[0];
    if (!file) return;
    msg.textContent = "uploading\u2026";
    try {
      const res = await fetch("/v1/plugins/upload", { method: "POST", body: file });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || res.statusText);
      msg.textContent = "";
      approveAndInstall(data, data.path);
    } catch (e) {
      msg.textContent = `upload failed: ${e.message}`;
    }
  };

  // installed-card actions
  host.querySelectorAll(".card[data-plugin]").forEach((card) => {
    const name = card.dataset.plugin;
    const schema = plugins.find((x) => x.name === name)?.manifest?.config;
    card.querySelector(".plg-config")?.addEventListener("click", async () => {
      let panel = card.querySelector(".plg-config-panel");
      if (panel) { panel.hidden = !panel.hidden; return; }
      const config = await api(`/v1/plugins/${encodeURIComponent(name)}/config`).catch(() => null);
      if (!config) {
        let error = card.querySelector(".plg-config-error");
        if (!error) { error = document.createElement("div"); error.className = "plg-config-error"; card.append(error); }
        loadError(error, "ember settings", () => { error.remove(); card.querySelector(".plg-config").click(); });
        return;
      }
      const current = config.values || {};
      panel = document.createElement("div");
      panel.className = "plg-config-panel";
      panel.style.marginTop = "var(--s2)";
      panel.innerHTML = (schema || []).map((f) => {
        const val = current[f.key] ?? f.default ?? "";
        const help = f.help ? `<div class="meta" style="opacity:.8">${esc(f.help)}</div>` : "";
        if (f.type === "boolean") {
          return `<label class="meta" style="display:block;margin:6px 0">
            <input type="checkbox" data-key="${esc(f.key)}" data-type="boolean" ${val ? "checked" : ""}>
            ${esc(f.label)}${help}</label>`;
        }
        if (f.type === "list") {
          const lines = Array.isArray(val) ? val.join("\n") : "";
          return `<label class="meta" style="display:block;margin:6px 0">${esc(f.label)}${help}
            <textarea data-key="${esc(f.key)}" data-type="list" rows="3"
              style="width:100%;font:inherit">${esc(lines)}</textarea></label>`;
        }
        return `<label class="meta" style="display:block;margin:6px 0">${esc(f.label)}${help}
          <input data-key="${esc(f.key)}" data-type="${esc(f.type)}" value="${esc(String(val))}"
            style="width:100%;font:inherit"></label>`;
      }).join("") + `
        <div class="tend-actions">
          <button class="btn plg-config-save">save</button>
          <span class="meta plg-config-note"></span>
        </div>`;
      card.append(panel);
      panel.querySelector(".plg-config-save").onclick = async () => {
        const values = {};
        panel.querySelectorAll("[data-key]").forEach((el) => {
          const t = el.dataset.type;
          values[el.dataset.key] =
            t === "boolean" ? el.checked
            : t === "number" ? Number(el.value) || 0
            : t === "list" ? el.value.split("\n").map((x) => x.trim()).filter(Boolean)
            : el.value;
        });
        try {
          await apiPost(`/v1/plugins/${encodeURIComponent(name)}/config`, { values });
          panel.querySelector(".plg-config-note").textContent =
            "saved ✓ — the ember picks it up within a few minutes";
        } catch (e) {
          panel.querySelector(".plg-config-note").textContent = e.message;
        }
      };
    });
    card.querySelector(".plg-update")?.addEventListener("click", async (ev) => {
      msg.textContent = "fetching the update (checking its signature)\u2026";
      try {
        const staged = await apiPost("/v1/plugins/registry/stage", {
          name, version: ev.target.dataset.version });
        msg.textContent = "";
        approveAndInstall(staged, staged.path);
      } catch (e) {
        msg.textContent = e.message;
      }
    });
    card.querySelector(".plg-toggle").onclick = async (ev) => {
      const enabled = ev.target.dataset.enabled === "1";
      await apiPost(`/v1/plugins/${encodeURIComponent(name)}/enable`, { enabled: !enabled });
      paintPlugins(host);
    };
    card.querySelector(".plg-uninstall").onclick = async () => {
      const ok = await confirmDanger({
        title: `Put out ${name}?`,
        body: "It stops and loses its access. Anything it saved stays " +
          "on disk \u2014 nothing of yours is deleted.",
        action: "remove",
      });
      if (!ok) return;
      const res = await fetch(`/v1/plugins/${encodeURIComponent(name)}`, { method: "DELETE" });
      const data = await res.json();
      if (res.ok) {
        alertNote(`removed \u2014 its saved data stays at ${data.data_dir_kept}`);
        paintPlugins(host);
      }
    };
  });
}

function alertNote(text) {
  // house rule: never browser alert(); a transient meta line instead
  const el = document.createElement("p");
  el.className = "meta";
  el.textContent = text;
  document.querySelector("#integration-subject")?.prepend(el);
  setTimeout(() => el.remove(), 8000);
}

export async function mount(view, helpers) {
  initHelpers(helpers);
  const { part = "", search = "" } = configurationRoute() || {};
  const entry = connectionCatalog().find((r) => r.href === `#/integrations/${part}`);
  const titles = { add: "Add a connection", imports: "Import a source", access: "API access & activity" };
  const title = entry?.name || (Object.hasOwn(titles, part) ? titles[part] : "") || (!part || /^connected\/\d+$/.test(part) ? "Integrations" : "Connection not found");
  view.classList.add("configuration");
  const overview = !part || /^connected\/\d+$/.test(part);
  view.innerHTML = (overview ? `<div class="config-heading"><h1 class="pagehead" tabindex="-1">Integrations</h1>
    <a class="btn connection-add" href="#/integrations/add">Add a connection</a></div>` : heading(title, "integrations"))
    + `<div id="integration-subject"></div>`;
  focusHeading(view);
  const host = view.querySelector("#integration-subject");
  const painters = { ai: paintAnthropic, embeddings: paintEmbeddings, gmail: paintGmail, calendar: paintCalendar,
    hearthfs: paintHearthfs, vehicles: paintVehicles, embers: paintPlugins, access: paintAgentAccess,
    slack: (el) => paintChannels(el, helpers), phone: (el) => paintPair(el, { visitRule: true }),
    apps: async (el) => (await import("/assets/connections.js")).mount(el, helpers),
  };
  await region(host, title.toLowerCase(), async () => {
    if (Object.hasOwn(painters, part)) return painters[part](host);
    if (part.startsWith("imports/")) return mountImport(host, part.slice(8), helpers);
    if (!part || part === "add" || part === "imports" || /^connected\/\d+$/.test(part)) return mountIndex(host, helpers, part, search);
    host.innerHTML = `<p><a href="#/integrations/add">Find a connection</a></p>`;
  });
}
