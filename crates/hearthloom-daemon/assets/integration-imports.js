import { loadError } from "/assets/supervision.js";
import { containDialog } from "/assets/dialogs.js";
import { watchVault, vaultEpoch, escape as esc, region } from "/assets/configuration.js";

let api, apiPost;
let REMOUNT = () => {};
const ACTOR = "human:dashboard";
const DETACHED_ADAPTERS = ["mbox", "openai", "facebook", "markdown", "notion", "linkedin", "apple-health"];
/* ————— the imports directory ————— */

/* Each entry: how to OBTAIN the export, then the ways in — `upload`
   (accept = file-picker filter, lands in the inbox drop folder),
   `local` (copy/CLI instructions verbatim), `adapter` (daemon-side
   run-now via /v1/ingest/local, for TCC-gated or archive-dir sources).
   `key` ties the card to the Downloads scanner (item 16) — cards with
   one get "found in Downloads" rows and the move-into-place path input.
   `localOnly` marks adapters that read a personal machine's own files —
   a cloud node hides their run button (item 17). */
export const IMPORTS = [
  {
    name: "Mail (Gmail / mbox)",
    key: "mbox",
    what: "email becomes searchable episodes; senders become people.",
    obtain: "Google Takeout → Mail → export. Other providers: any RFC-4180 .mbox file.",
    upload: ".mbox",
    uploadNote: "up to 250MB here; bigger archives need the filtered pipeline:",
    local: "hearthloom ingest mbox <file> --include-labels Sent,Personal,Starred\n# or drop a ≤250MB .mbox into ~/.hearthloom/inbox/",
    extract: [{ source: "mbox", label: "mbox" }],
  },
  {
    name: "Calendar (.ics)",
    key: "ics",
    what: "events with places and attendees.",
    obtain: "Google Calendar → Settings → export; Apple Calendar → File → Export.",
    upload: ".ics",
    local: "drop the .ics into ~/.hearthloom/inbox/  # or: hearthloom ingest ics <file>",
  },
  {
    name: "Claude.ai conversations",
    key: "chatlog",
    what: "your Claude conversations, owner-aware.",
    obtain: "Claude → Settings → Privacy → export data. You get conversations.json.",
    upload: ".json",
    local: "drop conversations.json into ~/.hearthloom/inbox/  # or: hearthloom ingest chatlog <file>",
    extract: [{ source: "chatlog-claude", label: "Claude" }],
  },
  {
    name: "Claude Code sessions",
    localOnly: true,
    what: "coding sessions as work episodes.",
    obtain: "nothing to obtain — reads ~/.claude on this machine.",
    adapter: "claude-code",
    local: "hearthloom ingest claude-code",
  },
  {
    name: "iMessage",
    key: "imessage",
    localOnly: true,
    what: "message history, thread-day bundles.",
    obtain: "nothing to obtain — reads the local Messages database.",
    adapter: "imessage",
    adapterNote: "needs Full Disk Access on the daemon; if it fails, Finder-drag the file instead (Finder always has access).",
    upload: "chat.db",
    local: "Finder-drag ~/Library/Messages/chat.db into ~/.hearthloom/inbox/",
    extract: [{ source: "imessage", label: "iMessage" }],
  },
  {
    name: "Apple Photos (location trace)",
    key: "photos",
    localOnly: true,
    what: "where you were, from photo metadata — feeds the Atlas.",
    obtain: "nothing to obtain — reads the local Photos library.",
    adapter: "photos",
    upload: "Photos.sqlite",
    local: "Finder-drag ~/Pictures/Photos Library.photoslibrary/database/Photos.sqlite into ~/.hearthloom/inbox/",
  },
  {
    name: "Chrome history",
    localOnly: true,
    what: "browsing as a research trace.",
    obtain: "nothing to obtain — reads the local Chrome profile.",
    adapter: "chrome",
    local: "hearthloom ingest chrome",
  },
  {
    name: "Git repositories",
    localOnly: true,
    what: "commits become a work spine; repos become Projects.",
    obtain: "nothing to obtain — point it at any local clone.",
    local: "hearthloom ingest git <repo-path>",
  },
  {
    name: "Substack",
    what: "your published writing (works on custom domains).",
    obtain: "nothing to download — fetches from the archive API.",
    local: "hearthloom ingest substack <publication-url>",
    extract: [{ source: "substack", label: "Substack" }],
  },
  {
    name: "Apple Health",
    key: "apple-health",
    adapter: "apple-health",
    adapterNote: "runs the staged export at ~/.hearthloom/archives/apple-health (upload or import it first)",
    what: "one health_day aggregate per day + workouts/ECG/clinical; numbers go to the query sidecar.",
    obtain: "Health app → profile picture → Export All Health Data → export.zip.",
    upload: ".zip",
    local: "drop export.zip into ~/.hearthloom/inbox/",
    extract: [{ source: "apple-health", label: "Apple Health" }],
  },
  {
    name: "Facebook",
    key: "facebook",
    upload: ".zip",
    uploadNote: "the original DYI zip works — it stages itself; then press run.",
    what: "posts, albums, messages, events, groups — structural, no LLM burn.",
    obtain: "facebook.com/dyi → Download Your Information → JSON format, all time.",
    adapter: "facebook",
    adapterNote: "extract the archive first (see below), then run.",
    local: "unzip the DYI archive to ~/.hearthloom/archives/facebook/  # then press run",
  },
  {
    name: "LinkedIn",
    key: "linkedin",
    upload: ".zip",
    uploadNote: "the original export zip works — it stages itself; then press run.",
    what: "career spine (positions, education, honors, articles) + the richest connections registry.",
    obtain: "linkedin.com → Settings → Data privacy → Get a copy of your data (full archive).",
    adapter: "linkedin",
    adapterNote: "extract the archive first (see below), then run.",
    local: "unzip the export to ~/.hearthloom/archives/linkedin/  # then press run",
  },
  {
    name: "ChatGPT",
    key: "openai",
    upload: ".zip",
    uploadNote: "the original export zip works — it stages itself; then press run.",
    what: "every conversation becomes an episode; images preserved.",
    obtain: "ChatGPT → Settings → Data controls → Export data. You get a zip.",
    adapter: "openai",
    adapterNote: "extract the export first (see below), then run.",
    local: "unzip the export to ~/.hearthloom/archives/openai/  # then press run",
    estimateOpenai: true,
    extract: [{ source: "openai", label: "ChatGPT" }],
    methodNote: "One export, two ways in — use ONE, never both (they'd ingest the same conversations twice). <b>Full export</b> (this card's run/upload): parses the whole zip — every conversation plus preserved images; the complete path. <b>Single conversations.json</b>: drop just that file into the inbox — no images, and huge accounts may find it truncated; only for when that file is all you have.",
  },
  {
    name: "Notion",
    key: "notion",
    upload: ".zip",
    uploadNote: "the original export zip works — it stages itself; then press run.",
    what: "pages become notes (re-imports update, never duplicate; images preserved).",
    obtain: "Notion → Settings → Workspace → Export all workspace content (Markdown & CSV).",
    adapter: "notion",
    adapterNote: "extract the export first (see below), then run.",
    local: "unzip the export to ~/.hearthloom/archives/notion/  # then press run",
  },
  {
    name: "Rewind (rescue)",
    what: "the lifelogger that was remote-killed on 2025-12-19 left years of screen-time and call transcripts stranded on your disk — this rescues them: app sessions become one episode per day, recorded conversations become transcripts. Reads the frozen database in place.",
    obtain: "nothing to fetch — if Rewind ever ran on this Mac, its database is at ~/Library/Application Support/com.memoryvault.MemoryVault/. Newer installs encrypted it (db-enc.sqlite3): decrypt once with sqlcipher (run now shows the exact commands), then paste the decrypted copy's path below.",
    adapter: "rewind",
    localOnly: true,
    pathInput: "(optional) /path/to/decrypted/rewind.sqlite3 — blank uses the default location",
    local: "POST /v1/ingest/local {\"adapter\":\"rewind\"}  # or point path at a decrypted copy",
  },
  {
    name: "Markdown vault (Obsidian · Logseq · Reflect)",
    what: "every .md becomes a live note — wiki-links, tags, frontmatter dates and images preserved; the vault is read in place, never moved or written; re-imports update, never duplicate.",
    obtain: "any folder of markdown files — an Obsidian vault, a Logseq graph, a Reflect Open export. Paste its full path below.",
    adapter: "markdown",
    localOnly: true,
    pathInput: "/full/path/to/your/vault",
    mount: true,
    adapterNote: "imports the vault at the path above (staying in Obsidian? mount instead)",
    local: 'still living in the vault day-to-day? "mount as virtual source" keeps it at origin — Ask searches it live, and you promote only what\'s worth keeping. "run now" imports it as editable Hearthloom notes.',
  },
];

// Extraction-tier options, one <select> per source a card feeds. `tiers`
// is the source→{tier,default_tier} map from /v1/integrations/extraction;
// a source absent from the map (LLM not configured, say) still renders at
// its own resolved value. "disabled" turns entity mining off for that
// source — the record still ingests, it just skips the LLM pass.
const EXTRACT_TIERS = ["disabled", "low", "medium", "high"];
const EXTRACT_TIER_LABEL = {
  disabled: "no extraction", low: "low", medium: "medium", high: "high",
};

function extractRow(entry, tiers) {
  if (!entry.extract) return "";
  const multi = entry.extract.length > 1;
  const selects = entry.extract.map((e) => {
    const cur = tiers[e.source] || {};
    const val = cur.tier || "disabled";
    const def = cur.default_tier || "disabled";
    const opts = EXTRACT_TIERS.map((t) =>
      `<option value="${t}" ${t === val ? "selected" : ""}>${EXTRACT_TIER_LABEL[t]}${
        t === def ? " · recommended" : ""}</option>`).join("");
    return `<label class="meta" style="display:flex;gap:var(--s2);align-items:center">
      ${multi ? `<span style="width:64px">${esc(e.label)}</span>` : ""}
      <select class="imp-extract" data-source="${esc(e.source)}">${opts}</select></label>`;
  }).join("");
  const rerun = entry.extract.map((e) =>
    `<a href="#" class="imp-rerun" data-source="${esc(e.source)}">re-interpret ${esc(e.label)} at high quality</a>`
  ).join(" · ");
  return `<details class="meta"><summary>entity extraction${
    multi ? "" : ` — <span class="imp-extract-cur">${esc(
      EXTRACT_TIER_LABEL[(tiers[entry.extract[0].source] || {}).tier || "disabled"])}</span>`}</summary>
    <div style="margin:var(--s1) 0 0; display:flex; flex-direction:column; gap:var(--s1)">
      <span>how hard the LLM mines people, orgs and places from this source's text.</span>
      ${selects}
      <span class="meta">${rerun} — stronger verdicts replace weaker ones, never pile up.</span>
    </div></details>`;
}

// One "found in Downloads" row (item 16): import = MOVE into place by
// default; the checkbox keeps the original. An over-limit mbox gets the
// warning instead of a dead-end move.
function foundRow(f) {
  const size = f.bytes ? ` (${Math.round(f.bytes / 1e6) || "<1"} MB)` : "";
  return `
    <div class="imp-found-row" data-path="${esc(f.path)}" data-key="${esc(f.key)}">
      <span class="meta">📥 found <b>${esc(f.name)}</b>${size} in Downloads</span>
      ${f.warn
        ? `<span class="meta imp-warn">⚠ ${esc(f.warn)}</span>`
        : `<button class="btn imp-place">import → ${esc(f.dest)}</button>
           <label class="meta"><input type="checkbox" class="imp-keep"> keep a copy</label>`}
    </div>`;
}


/// Cars an ember reports drives for (v60): who's in them. Owning a car
/// doesn't make every drive yours — these settings, plus your phone's
/// evidence, decide whose drive each one was. Hidden until a car exists.
const STATUS_KEY = { "apple-health": "health" };
function importStatusLine(entry, imports) {
  const key = importStatusKey(entry);
  let out = imports?.running?.includes(key) ? `<p class="meta imp-status">Importing…</p>` : "";
  const s = imports?.last?.[key];
  if (s) {
    const when = (s.ts || "").slice(0, 16).replace("T", " ");
    const nums = Object.entries(s.summary || {})
      .filter(([, v]) => typeof v === "number" && v > 0)
      .slice(0, 4)
      .map(([k, v]) => `${v.toLocaleString()} ${k.replace(/_/g, " ")}`)
      .join(" · ");
    out += `<p class="meta imp-status">✓ last import ${esc(when)}${nums ? ` — ${esc(nums)}` : ""}</p>`;
  }
  // the LLM phase: the import isn't really "done" until interpretation
  // has chewed through the backlog — show progress + a rough forecast
  const interp = imports?.interpreting?.[key];
  out += `<p class="meta imp-status imp-interp" data-interp-key="${esc(key)}">${interp ? interpLine(interp, imports, key) : ""}</p>`;
  return out;
}

// The one honest sentence about interpretation progress. A local
// forecast only exists when THIS node is doing the extracting — a
// delegating node's backlog drains at the peer's pace, in jumps, as
// verdicts sync back (a frozen "~7m left" reads as a stall).
function interpLine(interp, imports, key) {
  const n = Number(interp.pending).toLocaleString();
  let line;
  if (imports?.llm_blocked) {
    line = `🧠 interpreting — ${n} to go — <b>paused: the AI provider needs attention</b> (see the AI provider card)`;
  } else if (!interp.pending) {
    line = ""; // only the failed warning below
  } else if (imports?.llm_delegated || imports?.llm_here === false) {
    line = `🧠 interpreting on your always-on node — ${n} to go (progress lands here as it syncs back)`;
  } else {
    line = `🧠 interpreting — ${n} to go, ~${interp.forecast_minutes}m left`;
  }
  // Failures never vanish silently: report the count, the captured
  // reason, and the way back into the queue.
  if (interp.failed) {
    const why = interp.error?.error ? ` — ${esc(interp.error.error)}` : "";
    line += `${line ? "<br>" : ""}⚠ ${Number(interp.failed).toLocaleString()} couldn't be interpreted${why} · <a href="#" class="imp-retry-failed" data-source="${esc(key)}">try again</a>`;
  }
  return line;
}

function importCard(entry, idx, tiers, found, node, imports) {
  const cloud = node === "cloud";
  const hits = !cloud && entry.key ? found.filter((f) => f.key === entry.key) : [];
  return `
    <div class="card" data-import="${idx}" ${entry.key ? `data-key="${esc(entry.key)}"` : ""} ${entry.adapter ? `data-adapter="${esc(entry.adapter)}"` : ""}>
      <h3 class="imp-name">${esc(entry.name)}</h3>
      <p class="imp-what">${esc(entry.what)}</p>
      <details class="meta imp-obtain"><summary>where do I get it?</summary>
        <div style="margin-top:var(--s1)">${esc(entry.obtain)}</div></details>
      ${entry.methodNote ? `<details class="meta"><summary>two methods — which one?</summary>
        <div style="margin-top:var(--s1)">${entry.methodNote}</div></details>` : ""}
      <div class="imp-status-host">${importStatusLine(entry, imports)}</div>
      ${hits.slice(0, 2).map(foundRow).join("")}
      ${hits.length > 2 ? `
        <a href="#" class="meta imp-found-more">…and ${hits.length - 2} more found in Downloads — review all</a>
        <div class="imp-found-modal" hidden>
          <div class="imp-found-box">
            <div class="task-row" style="justify-content:space-between; align-items:baseline">
              <b>Found in Downloads — ${esc(entry.name)}</b>
              <button class="btn btn-quiet imp-found-close">close</button>
            </div>
            <div class="imp-found-scroll">${hits.map(foundRow).join("")}</div>
          </div>
        </div>` : ""}
      ${entry.pathInput && !cloud ? `
        <div class="searchbar" style="margin:var(--s1) 0">
          <input class="imp-path" placeholder="${esc(entry.pathInput)}" style="flex:1" spellcheck="false">
        </div>` : ""}
      <div class="tend-actions" style="align-items:center; flex-wrap:wrap">
        ${entry.upload ? `
          <button class="btn imp-upload" data-accept="${esc(entry.upload)}">upload ${esc(entry.upload)}</button>` : ""}
        ${entry.adapter && !(cloud && entry.localOnly) ? `
          <button class="btn imp-run" data-adapter="${esc(entry.adapter)}"
            ${entry.adapterNote ? `title="${esc(entry.adapterNote)}"` : ""}>run now</button>` : ""}
        ${entry.mount && !cloud ? `
          <button class="btn btn-quiet imp-mount"
            title="keep the vault at origin; Ask searches it live, promote what's worth keeping">mount as virtual source</button>` : ""}
        ${cloud && entry.localOnly ? `
          <span class="meta">reads a personal machine's own files — run this from your local node</span>` : ""}
        ${!cloud && entry.key ? `
          <a href="#" class="meta imp-choose-toggle">somewhere else? move it into place…</a>` : ""}
        <details class="meta"><summary>running locally</summary>
          <pre style="white-space:pre-wrap; margin:var(--s1) 0 0">${esc(entry.local)}</pre>
          ${entry.uploadNote ? `<div>${esc(entry.uploadNote)}</div>` : ""}
        </details>
        ${extractRow(entry, tiers)}
      </div>
      ${!cloud && entry.key ? `
        <div class="imp-choose searchbar" hidden style="margin-top:var(--s1)">
          <input class="imp-choose-path" placeholder="/full/path/to/the/export (file or extracted folder)" style="flex:1" spellcheck="false">
          <label class="meta"><input type="checkbox" class="imp-keep"> keep a copy</label>
          <button class="btn imp-place-path">move into place</button>
        </div>` : ""}
      ${entry.estimateOpenai ? `<p class="meta imp-estimate" style="margin-top:var(--s1)">sizing the export…</p>` : ""}
      <p class="meta imp-note" hidden></p>
    </div>`;
}

// Human $ / count formatting for the pre-flight estimate.
const fmtUsd = (n) => n < 0.01 ? "<$0.01" : `$${n.toFixed(2)}`;
const fmtNum = (n) => Number(n).toLocaleString();

async function paintOpenaiEstimate(card) {
  const el = card.querySelector(".imp-estimate");
  if (!el) return;
  const est = await api("/v1/integrations/openai/estimate").catch(() => null);
  if (!est) { loadError(el, "import estimate", () => paintOpenaiEstimate(card)); return; }
  if (!est.found) {
    el.innerHTML = `<span class="kind">before you run</span> no export found at
      <code>~/.hearthloom/archives/openai/</code> yet — unzip it there first.`;
    return;
  }
  const conv = fmtNum(est.est_conversations);
  const mb = Math.round(est.bytes / 1e6);
  if (est.extract_tier === "disabled") {
    el.innerHTML = `<span class="kind">ready</span> ~${conv} conversations (${mb} MB).
      Ingest is free; entity extraction is <b>off</b> for this source (change it above to spend on mining people/orgs).`;
  } else {
    el.innerHTML = `<span class="kind">before you run</span> ~${conv} conversations (${mb} MB).
      Ingest is free; entity extraction at <b>${esc(est.extract_tier)}</b> tier
      (${esc(est.extract_model || "?")}) is a rough <b>${fmtUsd(est.est_extract_usd)}</b>
      over idle cycles. <span class="meta">${esc(est.rate_note)}</span>`;
  }
}

function wireImports(host) {
  host.querySelectorAll(".imp-upload").forEach((btn) => {
    btn.onclick = () => {
      const note = btn.closest(".card").querySelector(".imp-note");
      const input = document.createElement("input");
      input.type = "file";
      const accept = btn.dataset.accept;
      if (accept.startsWith(".")) input.accept = accept;
      input.onchange = async () => {
        const file = input.files?.[0];
        if (!file) return;
        note.hidden = false;
        note.textContent = `uploading ${file.name}…`;
        try {
          const res = await fetch(`/v1/inbox/upload?filename=${encodeURIComponent(file.name)}`, {
            method: "POST", body: file,
          });
          const data = await res.json();
          note.textContent = res.ok
            ? `✓ ${data.saved} — ${data.note}`
            : `✗ ${data.error || res.statusText}`;
        } catch (err) {
          note.textContent = `✗ ${err.message}`;
        }
      };
      input.click();
    };
  });
  host.querySelectorAll(".imp-run").forEach((btn) => {
    btn.onclick = async () => {
      const note = btn.closest(".card").querySelector(".imp-note");
      // Immediate feedback: disable + spinner while the request is in flight
      // (item 6). Detached ingests return "started"; the spinner then clears
      // and the note explains progress lands in daemon.log.
      const label = btn.textContent;
      btn.disabled = true;
      btn.innerHTML = `<span class="spinner"></span> running…`;
      note.hidden = false;
      note.textContent = "starting… (big archives run detached — progress in daemon.log)";
      // a card with a path field (markdown vault) sends it along
      const path = btn.closest(".card").querySelector(".imp-path")?.value.trim();
      const res = await apiPost("/v1/ingest/local",
        { actor: ACTOR, adapter: btn.dataset.adapter, ...(path ? { path } : {}) })
        .catch((e) => ({ error: e.message }));
      note.textContent = res?.error ? `✗ ${res.error}` : `✓ ${res.summary || res.note || "started"}`;
      // detached archive imports keep the spinner until the daemon says
      // the run finished, then the card repaints with its result line
      if (!res?.error && DETACHED_ADAPTERS.includes(btn.dataset.adapter)) {
        btn.dataset.label = label;
        btn.innerHTML = `<span class="spinner"></span> importing…`;
        const poll = setInterval(async () => {
          if (!document.contains(btn)) { clearInterval(poll); return; }
          const now = await api("/v1/integrations/imports").catch(() => null);
          if (!now) {
            clearInterval(poll);
            loadError(note, "import status", REMOUNT);
          } else if (!now.running.includes(STATUS_KEY[btn.dataset.adapter] || btn.dataset.adapter)) {
            clearInterval(poll);
            btn.disabled = false;
            btn.textContent = label;
            note.innerHTML = `<button class="btn btn-quiet">Refresh import status</button>`;
            note.querySelector("button").onclick = REMOUNT;
          }
        }, 4000);
        return;
      }
      btn.disabled = false;
      btn.textContent = label;
    };
  });
  // 1b's second verb: keep the vault at origin as a plain-dir virtual
  // source (no HearthFS app required) — Ask gets vsearch/vfetch over it,
  // promotion stays the explicit materialization step.
  host.querySelectorAll(".imp-mount").forEach((btn) => {
    btn.onclick = async () => {
      const card = btn.closest(".card");
      const note = card.querySelector(".imp-note");
      note.hidden = false;
      const path = card.querySelector(".imp-path")?.value.trim();
      if (!path) { note.textContent = "✗ enter the vault's full path first"; return; }
      const stem = path.split("/").filter(Boolean).pop() || "notes";
      const name = "vault-" + stem.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 24);
      btn.disabled = true;
      try {
        await apiPost("/v1/sources/virtual", {
          actor: ACTOR, name, adapter: "hearthfs",
          config: { mount: path, magic: false },
        });
        note.textContent = `✓ mounted as virtual source “${name}” — it stays at origin; Ask can search it live, and you can promote files worth keeping into the record`;
      } catch (err) {
        // older builds without virtual sources degrade to import-only
        note.textContent = `✗ couldn't mount (${err.message}) — you can still import it as notes instead`;
      }
      btn.disabled = false;
    };
  });
  // overflowed "found in Downloads" rows live in a scrollable modal
  // instead of eating the card's vertical space
  host.querySelectorAll(".imp-found-more").forEach((a) => {
    a.onclick = (e) => {
      e.preventDefault();
      const dialog = a.closest(".card").querySelector(".imp-found-modal");
      dialog.hidden = false;
      containDialog(dialog, () => { dialog.hidden = true; }, "Detected import files");
    };
  });
  host.querySelectorAll(".imp-found-close").forEach((btn) => {
    btn.onclick = () => { btn.closest(".imp-found-modal").hidden = true; };
  });
  host.querySelectorAll(".imp-found-modal").forEach((m) => {
    m.onclick = (e) => { if (e.target === m) m.hidden = true; };
  });
  host.querySelectorAll(".imp-rerun").forEach((a) => {
    a.onclick = async (e) => {
      e.preventDefault();
      const note = a.closest(".card").querySelector(".imp-note");
      note.hidden = false;
      note.textContent = "re-queueing…";
      const res = await apiPost("/v1/integrations/extraction/rerun",
        { actor: ACTOR, source: a.dataset.source, tier: "high" })
        .catch((err) => ({ error: err.message }));
      note.textContent = res?.error ? `✗ ${res.error}`
        : `✓ ${res.requeued} episodes re-queued — ${res.note}`;
    };
  });
  host.querySelectorAll(".imp-extract").forEach((sel) => {
    sel.onchange = async () => {
      const card = sel.closest(".card");
      const note = card.querySelector(".imp-note");
      const prev = sel.dataset.prev || sel.value;
      try {
        const res = await apiPost("/v1/integrations/extraction",
          { source: sel.dataset.source, tier: sel.value });
        sel.value = res.tier; // reflect the resolved value
        sel.dataset.prev = res.tier;
        const cur = sel.closest("details")?.querySelector(".imp-extract-cur");
        if (cur) cur.textContent = EXTRACT_TIER_LABEL[res.tier] || res.tier;
        // A tier change moves the cost — refresh any estimate on this card.
        if (card.querySelector(".imp-estimate")) paintOpenaiEstimate(card);
      } catch (err) {
        sel.value = prev;
        note.hidden = false;
        note.textContent = `✗ couldn't save extraction tier: ${err.message}`;
      }
    };
  });
  host.querySelectorAll(".card").forEach((card) => {
    if (card.querySelector(".imp-estimate")) paintOpenaiEstimate(card);
  });

  // — Downloads move-into-place (item 16) —
  const place = async (card, path, key, keepCopy, busyEl) => {
    const note = card.querySelector(".imp-note");
    note.hidden = false;
    note.textContent = keepCopy ? "copying into place…" : "moving into place…";
    if (busyEl) busyEl.disabled = true;
    const res = await apiPost("/v1/integrations/downloads/place",
      { path, key, keep_copy: keepCopy }).catch((e) => ({ error: e.message }));
    if (busyEl) busyEl.disabled = false;
    if (res?.error) { note.textContent = `✗ ${res.error}`; return false; }
    note.textContent = `✓ ${res.note}`;
    if (card.querySelector(".imp-estimate")) paintOpenaiEstimate(card);
    return true;
  };
  host.querySelectorAll(".imp-found-row .imp-place").forEach((btn) => {
    btn.onclick = async () => {
      const row = btn.closest(".imp-found-row");
      const card = btn.closest(".card");
      const keep = row.querySelector(".imp-keep")?.checked || false;
      if (await place(card, row.dataset.path, row.dataset.key, keep, btn)) row.remove();
    };
  });
  host.querySelectorAll(".imp-choose-toggle").forEach((a) => {
    a.onclick = (e) => {
      e.preventDefault();
      const chooser = a.closest(".card").querySelector(".imp-choose");
      chooser.hidden = !chooser.hidden;
      if (!chooser.hidden) chooser.querySelector(".imp-choose-path").focus();
    };
  });
  host.querySelectorAll(".imp-place-path").forEach((btn) => {
    btn.onclick = async () => {
      const card = btn.closest(".card");
      const chooser = card.querySelector(".imp-choose");
      const path = chooser.querySelector(".imp-choose-path").value.trim();
      if (!path) return;
      const keep = chooser.querySelector(".imp-keep").checked;
      if (await place(card, path, card.dataset.key, keep, btn)) chooser.hidden = true;
    };
  });
}


export const importId = (entry) => entry.key || entry.adapter || (entry.name === "Git repositories" ? "git" : "substack");
export const importStatusKey = (entry) => STATUS_KEY[entry.adapter || entry.key] || entry.adapter || entry.key || importId(entry);

export async function mountImport(host, id, helpers) {
  ({ api, apiPost } = helpers);
  const entry = IMPORTS.find((e) => importId(e) === id);
  if (!entry) { host.innerHTML = "<p>Import source not found.</p>"; return; }
  REMOUNT = () => host.isConnected && region(host, entry.name, () => mountImport(host, id, helpers));
  const [extraction, dl, imports] = await Promise.all([
    api("/v1/integrations/extraction"), api("/v1/integrations/downloads"), api("/v1/integrations/imports"),
  ]);
  if (!host.isConnected) return;
  const tiers = Object.fromEntries((extraction.sources || []).map((s) => [s.source, s]));
  host.innerHTML = importCard(entry, 0, tiers, dl.found || [], dl.this_node || "local", imports)
    + `<div class="import-refresh" role="status"></div>`;
  wireImports(host);
  const refreshNote = host.querySelector(".import-refresh");
  const statusHost = host.querySelector(".imp-status-host");
  watchVault(statusHost, () => {
    statusHost.replaceChildren();
    region(refreshNote, "import status", async () => {
      const epoch = vaultEpoch();
      const fresh = await api("/v1/integrations/imports");
      if (epoch !== vaultEpoch() || !host.isConnected) return;
      statusHost.innerHTML = importStatusLine(entry, fresh);
      refreshNote.replaceChildren();
    });
  });
  const update = (now) => {
    const key = importStatusKey(entry);
    const running = (now.running || []).includes(key);
    const interp = now.interpreting?.[key];
    const btn = host.querySelector(".imp-run");
    if (btn) {
      btn.disabled = running || !!interp?.pending;
      btn.textContent = running ? "Importing…" : interp?.pending ? "Interpreting…" : "Run now";
    }
    const line = host.querySelector(".imp-interp");
    if (line) line.innerHTML = interp ? interpLine(interp, now, key) : "";
    return running || !!interp?.pending;
  };
  host.onclick = async (ev) => {
    const retry = ev.target.closest(".imp-retry-failed");
    if (!retry) return;
    ev.preventDefault();
    try { await apiPost("/v1/integrations/extraction/retry-failed", { source: retry.dataset.source }); await REMOUNT(); }
    catch { retry.textContent = "Couldn't retry interpretation. Try again"; }
  };
  if (update(imports)) {
    const poll = async () => {
      if (!host.isConnected) return;
      try {
        const now = await api("/v1/integrations/imports");
        if (!host.isConnected) return;
        if (update(now)) setTimeout(poll, 5000);
        else {
          refreshNote.innerHTML = `<button class="btn btn-quiet">Refresh import status</button>`;
          refreshNote.querySelector("button").onclick = REMOUNT;
        }
      } catch { loadError(refreshNote, "import status", poll); }
    };
    setTimeout(poll, 5000);
  }
}
