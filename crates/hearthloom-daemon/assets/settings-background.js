import { escape as esc, disclosure } from "/assets/configuration.js";
import { loadError } from "/assets/supervision.js";

export const PASS_GROUPS = [
  ["Summarize the record", ["daily_digest", "chapters", "weekly_review", "topic_pages"]],
  ["Find connections & issues", ["semantic_pairs", "opportunity_scan", "relationship_briefs", "lint"]],
  ["Keep sources current", ["gmail_pull", "photos_day_finalize", "health_day_finalize", "trips_finalize", "visits_finalize"]],
  ["Keep connections safe & current", ["friend_activity", "ember_removals"]],
];
export const PASS_COPY = {
  daily_digest: ["Daily summary", "Summarize your recent activity."],
  chapters: ["Monthly chapter titles", "Give each month a short title for your timeline."],
  weekly_review: ["Weekly review", "Summarize the week’s new ideas and connections."],
  topic_pages: ["Topic summaries", "Draft and revise topic notes for your review on Tend."],
  semantic_pairs: ["Related memories", "Find memories about similar things."],
  opportunity_scan: ["Matches for what you need", "Find new memories related to things you have said you need."],
  relationship_briefs: ["People summaries", "Update short histories of the people closest to you."],
  lint: ["Record checks", "Find contradictions and gaps that may need your attention."],
  gmail_pull: ["New Gmail messages", "Check for new mail if a mailbox’s live watch missed it."],
  photos_day_finalize: ["Photo day summaries", "Turn each day's photo locations into a summary."],
  health_day_finalize: ["Daily health summaries", "Summarize each day's activity and health readings."],
  trips_finalize: ["Completed trips", "Bring travel evidence together into trips."],
  visits_finalize: ["Places visited", "Bring phone, photo and calendar evidence together into visits."],
  friend_activity: ["Friends' updates", "Check connected friends for updates they share with you."],
  ember_removals: ["Blocked ember checks", "Switch off embers blocked by the registry, keep their data and tell you."],
};

export function groupWait(items, data) {
  const states = items.map((a) => passState(a, data.llm_configured));
  return states.length && states.every((s) => s === states[0]) && states[0].startsWith("Waiting for") ? states[0] : "";
}
const frequency = { cycle: "Every cycle (~6h)", daily: "Daily", weekly: "Weekly", monthly: "Monthly" };
const when = (ts) => ts ? new Date(ts).toLocaleString() : "Not yet";

export function passState(a, llm) {
  if (a.running) return "Running";
  if (a.last_failed_at) return a.enabled ? "Failed" : "Paused · last run failed";
  if (!a.enabled) return "Paused";
  if (a.scheduled_here === false) return "Not scheduled on this node";
  if (a.waiting_for) return `Waiting for ${a.waiting_for}`;
  if (a.llm && !llm) return "Waiting for AI provider";
  return "Scheduled";
}

export function passRow(a, data, sharedWait = "") {
  const canRun = !a.waiting_for && (!a.llm || data.llm_configured);
  const next = !a.enabled ? "Paused" : a.scheduled_here === false ? "Not scheduled on this node"
    : a.waiting_for ? `After ${a.waiting_for} is ready` : a.next_eligible_at && new Date(a.next_eligible_at) > new Date()
      ? `First cycle after ${when(a.next_eligible_at)}` : "Next eligible cycle";
  return disclosure(a.key, PASS_COPY[a.key]?.[0] || a.label, sharedWait ? "" : passState(a, data.llm_configured), `
    <p>${esc(PASS_COPY[a.key]?.[1] || a.detail)}</p>
    <p class="meta">${esc(a.label)} · <code>${esc(a.key)}</code></p>
    <label class="config-check"><input type="checkbox" class="auto-enabled" ${a.enabled ? "checked" : ""}>Turned on</label>
    <p class="meta auto-ready">${a.waiting_for ? `Waiting for ${esc(a.waiting_for)}. ` : ""}${canRun ? "Can run manually on this node." : a.waiting_for ? "Not able to run yet." : "Can't run here without an AI provider."}</p>
    <div class="config-form">
      <label>Cadence<select class="auto-freq">${data.frequencies.map((f) => `<option value="${esc(f)}" ${f === a.frequency ? "selected" : ""}>${esc(frequency[f] || f)}${f === a.default_frequency ? " · default" : ""}</option>`).join("")}</select></label>
      ${a.llm ? `<label>Model tier<select class="auto-tier">${["low", "medium", "high"].map((t) => `<option value="${t}" ${t === a.tier ? "selected" : ""}>${t}${t === a.default_tier ? " · default" : ""}</option>`).join("")}</select></label><a href="#/integrations/ai">AI providers & models</a>` : ""}
    </div>
    <p class="auto-times">Last success: ${esc(when(a.last_ran_at || a.last_run))}<br>Next run: ${esc(next)}${a.last_failed_at ? `<br>Last failure: ${esc(when(a.last_failed_at))}` : ""}</p>
    <button class="btn auto-run" ${!canRun || a.running ? "disabled" : ""}>${a.running ? "Running…" : "Run now"}</button>
    ${a.key === "visits_finalize" ? `<a class="section-link" href="#/integrations/phone">Calendar events as visits</a>` : ""}
    <p class="meta auto-note" role="status"></p>`);
}

export async function mount(host, { api, apiPost }) {
  const data = await api("/v1/settings/automations");
  if (!host.isConnected) return;
  const rows = data.automations || [];
  const known = new Set(PASS_GROUPS.flatMap(([, keys]) => keys));
  const groups = [...PASS_GROUPS, ["Other background work", rows.filter((a) => !known.has(a.key)).map((a) => a.key)]];
  host.innerHTML = `<p class="meta">Changes apply at the next cycle, roughly every six hours. Run now is a one-off; it doesn't move the schedule.</p>
    <div class="auto-refresh"></div>${groups.map(([name, keys]) => {
      const items = keys.map((key) => rows.find((a) => a.key === key)).filter(Boolean);
      return items.length ? `<section class="config-panel"><h2>${name}</h2><p class="meta auto-group-wait">${esc(groupWait(items, data))}</p>${items.map((a) => passRow(a, data, groupWait(items, data))).join("")}</section>` : "";
    }).join("")}`;
  const update = (fresh) => {
    for (const panel of host.querySelectorAll(".config-panel")) {
      const keys = [...panel.querySelectorAll("[data-group]")].map((el) => el.dataset.group);
      panel.querySelector(".auto-group-wait").textContent = groupWait((fresh.automations || []).filter((a) => keys.includes(a.key)), fresh);
    }
    for (const a of fresh.automations || []) {
      const row = host.querySelector(`[data-group="${CSS.escape(a.key)}"]`);
      if (!row) continue;
      row.querySelector(".config-value").textContent = row.closest(".config-panel").querySelector(".auto-group-wait").textContent ? "" : passState(a, fresh.llm_configured);
      const button = row.querySelector(".auto-run");
      button.disabled = a.running || !!a.waiting_for || (a.llm && !fresh.llm_configured);
      button.textContent = a.running ? "Running…" : "Run now";
      // Polling never replaces a control someone is using.
      row.querySelector(".auto-ready").innerHTML = passRow(a, fresh).match(/<p class="meta auto-ready">([\s\S]*?)<\/p>/)[1];
      row.querySelector(".auto-times").innerHTML = passRow(a, fresh).match(/<p class="auto-times">([\s\S]*?)<\/p>/)[1];
    }
  };
  let polling = false;
  const poll = async () => {
    if (polling || !host.isConnected) return;
    polling = true;
    const tick = async () => {
      if (!host.isConnected) { polling = false; return; }
      try {
        const fresh = await api("/v1/settings/automations");
        if (!host.isConnected) return;
        update(fresh);
        host.querySelector(".auto-refresh").innerHTML = "";
        if (fresh.automations.some((a) => a.running)) setTimeout(tick, 2500);
        else polling = false;
      } catch {
        polling = false;
        loadError(host.querySelector(".auto-refresh"), "background work status", poll);
      }
    };
    await tick();
  };
  host.querySelectorAll("[data-group]").forEach((row) => {
    const key = row.dataset.group;
    const a = rows.find((a) => a.key === key);
    const note = row.querySelector(".auto-note");
    const save = async (field, value, control) => {
      control.disabled = true;
      try {
        const saved = await apiPost("/v1/settings/automations", { key, [field]: value });
        Object.assign(a, saved);
        note.textContent = "Saved";
        await poll();
      } catch {
        if (field === "enabled") control.checked = a.enabled;
        else control.value = a[field];
        note.textContent = "Couldn't save. Try again.";
      } finally { control.disabled = false; }
    };
    row.querySelector(".auto-enabled").onchange = (e) => save("enabled", e.target.checked, e.target);
    row.querySelector(".auto-freq").onchange = (e) => save("frequency", e.target.value, e.target);
    const tier = row.querySelector(".auto-tier");
    if (tier) tier.onchange = (e) => save("tier", e.target.value, e.target);
    row.querySelector(".auto-run").onclick = async (e) => {
      e.target.disabled = true;
      try { await apiPost(`/v1/settings/automations/${encodeURIComponent(key)}/run`, {}); note.textContent = "Started"; await poll(); }
      catch { e.target.disabled = false; note.textContent = "Couldn't start this pass. Try again."; }
    };
  });
  if (rows.some((a) => a.running)) poll();
}
