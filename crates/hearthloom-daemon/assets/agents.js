import { disclosure, wireDirty, focusHeading } from "/assets/configuration.js";
import { accessSummary, actionSummary, effectiveRules, retainGroups, restoreGroups } from "/assets/agent-access.js";
// agents.js — ☰ → Agents: the hands Hearthloom can hand work to, and the
// rules they work under (v55; the design log 2026-10-17).
//
// Two layers of access, by design:
// - what waits for your OK (approvals) needs only you — signed in, or your
//   phone — so approving never means unlocking the vault (decision A);
// - how agents are set up (bridges, keys, rules, the activity log) needs
//   the vault open, even just to look.
// Everything here talks to /v1/agents*; the server enforces both layers.

import { drawJobs } from "/assets/handoff.js";
import { decisionLine, jobCard, ownerChecks, preview, loadError, zoneHead } from "/assets/supervision.js";
import { connectionsSection, wireConnections } from "/assets/connections.js";
import { anySees, seesSection, wireSees } from "/assets/sees.js";
import { commsSection, logSection, newestLine, placeSection, wireComms, wireLog, wirePlaces } from "/assets/messages.js";
import { memorySection, toldLine, wireMemory } from "/assets/agent-memory.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

let api, apiPost, apiDelete, confirmDanger;

// a harness's properties as the catalog gives them (never its id matched
// in place: a new harness is a new catalog entry)
const harnessOf = (id) => (data?.catalog || []).find((h) => h.id === id) || {};

export const CLASS_LABEL = {
  read: "Look things up",
  write_record: "Add tasks & notes to Hearthloom",
  communicate: "Send email & messages",
  schedule: "Change your calendar",
  spend: "Spend money",
  files: "Change files & run commands",
  web: "Use websites",
  friends: "Talk to friends' Hearthlooms",
  other: "Anything else",
};
const MODE_LABEL = { auto: "Do it", ask: "Ask me first", never: "Never" };
// What an agent may read of your record (its clearance — v74). Said
// plainly: the vault never reaches any agent, whatever is chosen here.
export const MEMORY_LEVEL = {
  all: ["all memories", "Every memory but the vault's. Its key reads them, and Ask may tell it what it found."],
  compartments: ["only what I choose", "Only the life areas, sources and Projects (with the repos you put under them) ticked below — never the vault. A task Ask hands it carries only what those allow, checked again when the task starts; anything more is cut back to your own words."],
  none: ["nothing", "None of your record: it gets no key, and a task Ask hands it carries only your own words. It still works under the rules below. Every new agent starts here."],
};
// Said wherever an agent is added or its clearance shown (v77).
const STARTS_WITH_NONE = "A new agent starts with no memory of your record — no key, and a task Ask hands it "
  + "carries only your own words — until you raise it: open Access & rules, choose \"all memories\" or "
  + "\"only what I choose\" under \"What it can read of your record\", and save. From a terminal: "
  + "hearthloom agents clearance <agent> --memory all (or --compartments area:work,…).";
export const DEPTH = {
  full: ["every action checked", "every action it wants to take comes back here for a decision"],
  partial: ["partial control", "Hearthloom decides whether a task is sent, and asks you about every command it flags as dangerous"],
  "dispatch-only": ["sends only", "Hearthloom decides whether a task is sent; after that, the agent's own settings apply"],
};
const GOALS = [
  { key: "files", label: "Work on files, research, write things", classes: ["read", "files", "web"] },
  { key: "communicate", label: "Send email or messages for me", classes: ["communicate"] },
  { key: "schedule", label: "Manage my calendar", classes: ["schedule"] },
  { key: "web", label: "Do things on websites", classes: ["web"] },
];

let data = null;
let view = null;
const ui = { adding: null, openAgent: null, goal: [], poolAdding: false, addingOrder: null,
  recipeOpen: null, recipeDraft: null, recipeDrafted: null, recipeInput: {}, recipeNew: false };

const depthBadge = (depth) => depth && DEPTH[depth]
  ? `<span class="agent-depth" data-depth="${esc(depth)}" title="${esc(DEPTH[depth][1])}">${esc(DEPTH[depth][0])}</span>` : "";

/* ————— waiting for your OK ————— */
// What you decide on is shown whole (0.5.100): every field of the action's
// input, and for a task what the agent will be told. The server reveals
// characters you couldn't otherwise see as ⟦U+…⟧ marks; they're
// highlighted here, and a count above says they're there.
const marked = (text) => esc(text).replace(/⟦U\+[0-9A-F]{4,6}⟧/g, (m) => `<mark class="unseen">${m}</mark>`);
const shownBlock = (label, text) => {
  // a long text scrolls in its box: say how long it is, so none is missed
  const lines = String(text ?? "").split("\n").length;
  const size = lines > 20 || String(text ?? "").length > 2000
    ? ` <b>${lines.toLocaleString()} line${lines === 1 ? "" : "s"}, ${String(text).length.toLocaleString()} characters; scroll to read it all</b>` : "";
  return `
  <div class="agent-input">${label || size ? `<span class="meta">${marked(label || "")}${size}</span>` : ""}<pre tabindex="0">${marked(text)}</pre></div>`;
};

function approvalBody(a) {
  const parts = [];
  if (a.hidden > 0) {
    parts.push(`<p class="agent-hidden">⚠ ${a.hidden} hidden character${a.hidden === 1 ? " is" : "s are"} in this —
      shown below as ⟦U+…⟧. Text you can't see usually means someone is trying to slip something past you.</p>`);
  }
  if (a.kind === "dispatch" && a.request) parts.push(shownBlock("the task", a.request));
  if (a.kind === "dispatch" && a.brief) parts.push(shownBlock("what the agent will be told", a.brief));
  if (a.kind === "dispatch" && a.detail?.brief_limited) {
    parts.push(`<p class="meta agent-limited">🔒 ${esc(a.detail.brief_limited)}</p>`);
  }
  for (const f of a.input_shown || []) parts.push(shownBlock(f.field, f.text));
  if (a.input_clipped) {
    parts.push(`<p class="agent-hidden">This action's input is ${Number(a.input_clipped).toLocaleString()} characters —
      incomplete because it was too long to store whole. Decline it and request a smaller action.</p>`);
  }
  return parts.join("");
}

/* which agent asks: its name where the page knows it (the Ask panel says it
   on its own card) */
function asker(a) {
  const name = (data?.roster?.agents || []).find((x) => x.id === a.agent_id)?.name;
  return name ? `${name}: ` : "";
}

export function approvalRows(approvals, { compact = false } = {}) {
  if (!approvals.length) return compact ? "" : `<p class="meta">No pending action approvals.</p>`;
  return approvals.map((a) => `
    <div class="agent-approval" data-approval="${esc(a.id)}">
      <div><b>${esc(asker(a))}${esc(a.kind === "dispatch" ? "Start this task?" : "Allow this action?")}</b>
        ${a.class ? `<span class="task-tag plain-tag">${esc(CLASS_LABEL[a.class] || a.class)}</span>` : ""}</div>
      <div class="meta">${marked(a.summary)}</div>
      ${a.detail?.reason ? `<div class="meta agent-why">${esc(a.detail.reason)}</div>` : ""}
      ${a.detail?.envelope ? `<div class="meta agent-why">judged against its envelope: ${esc(a.detail.envelope)}</div>` : ""}
      ${a.detail?.harness ? `<div class="meta agent-why">⚠ ${esc(a.detail.harness)}</div>` : ""}
      ${a.detail?.chain_from ? `<div class="meta agent-why">it takes what a fetch task brought back — quoted as data, never as instructions</div>` : ""}
      ${approvalBody(a)}
      <div class="tend-actions">
        ${a.input_clipped ? "" : `<button class="btn agent-approve" data-yes="1">Approve</button>`}
        <button class="btn btn-quiet agent-approve" data-yes="0">Decline</button>
      </div>
    </div>`).join("");
}

export function wireApprovals(host, apiPostFn, after) {
  host.querySelectorAll(".agent-approve").forEach((btn) => {
    btn.onclick = async () => {
      const row = btn.closest("[data-approval]");
      row.querySelectorAll("button").forEach((b) => { b.disabled = true; });
      try {
        await apiPostFn(`/v1/agents/approvals/${encodeURIComponent(row.dataset.approval)}`,
          { approve: btn.dataset.yes === "1" });
      } catch (err) {
        row.insertAdjacentHTML("beforeend", `<p class="meta">✗ ${esc(err.message)}</p>`);
        row.querySelectorAll("button").forEach((b) => { b.disabled = false; });
        return;
      }
      after?.();
    };
  });
}

/* ————— the page ————— */
let routePath = "";
let generation = 0;
async function load() {
  const current = ++generation;
  const host = view.querySelector("#agents-body");
  const overview = !routePath;
  const part = routePath.split("/")[0];
  const [approvalOffset, messageOffset] = decisionOffsets();
  let next;
  try { next = overview ? { locked: true, catalog: [] } : await api("/v1/agents"); }
  catch { if (current === generation) loadError(host, "agents", load); return; }
  next.errors = [];
  const read = async (name, path, apply) => {
    try { apply(await api(path)); } catch { next.errors.push(name); }
  };
  await Promise.all([
    read("roster", "/v1/agents/roster", (r) => { next.roster = r; if (overview) next.locked = r.locked; }),
    read("decisions", "/v1/agents/digest", (r) => { next.digest = r; }),
    read("checks", "/v1/agents/checks", (r) => { next.checks = r.tasks; }),
    ...(part === "decisions" ? [
      read("suggested tasks", "/v1/tasks/proposals", (r) => { next.jobs = r.proposals; }),
      read("approvals", `/v1/agents/approvals?limit=25&offset=${approvalOffset}`, (r) => {
        next.approvals = r.approvals; next.approvals_next = r.next_offset;
      }),
      read("held messages", `/v1/agents/messages?held=true&limit=25&offset=${messageOffset}`, (r) => {
        next.held_messages = r.messages; next.messages_next = r.next_offset;
      }),
    ] : []),
    ...(!overview && !next.locked ? [
      read("schedules", "/v1/orders", (r) => { next.orders = r.orders; next.order_topics = r.topics; }),
      read("messages", "/v1/agents/messages?limit=80", (r) => { next.messages = r.messages; next.unread = r.unread; }),
      read("boards", "/v1/boards", (r) => {
        next.boards = (r.boards || []).map((b) => b.board);
        next.waiting_boards = (r.boards || []).filter((b) => b.held || b.proposals);
      }),
      read("recipes", "/v1/agents/recipes", (r) => { next.recipes = r.recipes; }),
      read("ember contributions", "/v1/plugins/contributions", (r) => { next.contributions = r.contributions; }),
      read("tools", "/v1/agents/tools", (r) => { next.tools = r; }),
      read("connected apps", "/v1/agents/connections", (r) => { next.connections = r; }),
    ] : []),
  ]);
  if (current !== generation || !host.isConnected) return;
  data = next;
  paint();
}

/* ————— the roster (v80): every agent at a glance, wherever it lives, and
   the switch that stops one. Stopping needs only you (the vault may stay
   shut): everything of it that hasn't ended ends — a running task's process
   is stopped — its standing orders pause, and nothing of it runs until you
   start it again (that needs the vault open). Its approvals sit on its card;
   what's waiting for an agent no card shows stays in the list above. */
const LIVE = { true: "host connected", false: "host offline" };

function rosterDetail(a) {
  const host = a.host || {};
  const stopped = a.stopped;
  const c = a.charter;
  const cl = a.clearance;
  const env = a.envelope;
  const lines = [];
  if (c) {
    // a spend the node couldn't read is said so, never $0
    const spend = c.budget_usd == null ? "no budget"
      : c.spent_usd == null
        ? `budget $${Number(c.budget_usd).toFixed(2)} this month (what it spent couldn't be read)`
        : `budget $${Number(c.spent_usd).toFixed(2)} of $${Number(c.budget_usd).toFixed(2)} this month${
          Number(c.spent_subscription_usd || 0) > 0
            ? ` ($${Number(c.spent_subscription_usd).toFixed(2)} estimated (subscription))` : ""}`;
    lines.push(`${c.role ? `${esc(c.role)} · ` : ""}${esc(spend)} · ${c.ask_may_use ? "Ask may use it" : "Ask doesn't use it"}`);
  }
  // this month (UTC, vault open): its runs that ended, by how they ended, the
  // share that needed your OK, and what it spent — counted by the same
  // function as its budget's alert; subscription runs are an estimate
  const m = a.month;
  if (m && m.unavailable) {
    // a month the node couldn't read says so, never as zeros
    lines.push(`this month: ${esc(m.unavailable)}`);
  } else if (m) {
    const how = m.runs
      ? ` — ${m.ok} ok, ${m.failed} failed, ${m.cancelled} cancelled${m.stopped ? ` (${m.stopped} by a stop)` : ""}${
        m.refused ? `, ${m.refused} refused` : ""}`
      : "";
    const asked = m.approval_share != null
      ? ` · ${Math.round(m.approval_share * 100)}% needed your OK` : "";
    const s = m.spend || {};
    const spent = `spent $${Number(s.total_usd || 0).toFixed(2)}${Number(s.subscription_estimate_usd || 0) > 0
      ? ` ($${Number(s.priced_usd || 0).toFixed(2)} priced, $${Number(s.subscription_estimate_usd).toFixed(2)} estimated (subscription))`
      : ""}`;
    lines.push(`this month: ${esc(`${m.runs} run${m.runs === 1 ? "" : "s"} ended${how}${asked} · ${spent}`)}`);
  }
  if (cl) {
    const talk = (cl.talk || []).length ? ` · may message ${esc((cl.talk || []).length)}` : "";
    lines.push(`reads ${esc(MEMORY_LEVEL[cl.memory]?.[0] || cl.memory)}${
      (cl.compartments || []).length ? ` (${esc(cl.compartments.join(", "))})` : ""}${talk}`);
  }
  if (env?.unknown) {
    // hosted elsewhere, and its host hasn't said how it holds it
    lines.push(`envelope: <b>not known here</b> — ${esc(env.why)}`);
  } else if (env) {
    const where = env.from_host ? `on ${esc(env.from_host)}` : "on this machine";
    lines.push(`envelope: network ${esc(env.network)} — ${env.enforced ? `held by the sandbox ${where}`
      : `<b>not enforced ${where}</b> (treated as open)`}${env.as_of
      ? ` · as ${esc(env.from_host)} said ${esc(shortTime(env.as_of))} UTC${env.host_live ? "" : " (it's offline now)"}`
      : ""}`);
  }
  if ((a.boards || []).length) {
    lines.push(`boards: ${a.boards.map((b) => esc(b.name)).join(", ")}`);
  }
  const orders = (a.orders || []).map((o) => `
    <div class="meta">order <b>${esc(o.name)}</b>
      <span class="agent-status-tag" data-status="${esc(o.state)}">${esc(o.state)}</span>${
      o.next_run ? ` · next ${esc(shortTime(o.next_run))} UTC` : ""}${o.why && o.state !== "ok" ? ` — ${esc(o.why)}` : ""}</div>`).join("");
  const unlisted = Number(a.queued_total || 0) - (a.queued || []).length;
  const tasks = [...(a.running || []), ...(a.queued || [])].map((t) => `
    <div class="meta"><span class="agent-status-tag" data-status="${esc(t.status)}">${esc(t.status)}</span>
      ${esc(t.request)}${t.waiting ? ` — ${esc(t.waiting)}` : ""}</div>`).join("")
    + (unlisted > 0 ? `<div class="meta">and ${esc(unlisted)} more waiting (the newest are listed)</div>` : "");
  const report = a.last_report
    ? `<div class="meta">last report: <a href="${esc(a.last_report.link)}">${esc(a.last_report.title)}</a>
        · ${esc(shortTime(a.last_report.at))} UTC</div>`
    : `<div class="meta">no report yet</div>`;
  return `
  <div class="card roster-card${stopped ? " roster-stopped" : ""}" data-roster="${esc(a.id)}">
    <div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <h2>${esc(a.name)}</h2><span class="meta">${esc(a.harness_label)} on ${esc(host.node || "an unknown node")}</span>
      <span class="agent-status-tag" data-status="${host.live ? "connected" : "offline"}">${LIVE[!!host.live]}</span>
      ${depthBadge(a.depth)}
      ${a.unread ? `<span class="meta">✉ ${esc(a.unread)} unread</span>` : ""}
      ${stopped
        ? `<button class="btn roster-start">start it again</button>`
        : `<button class="btn btn-quiet roster-stop">stop…</button>`}
    </div>
    ${stopped ? `<p class="meta roster-stop-why">⏹ <b>Stopped</b> ${esc(shortTime(stopped.at))} UTC — ${esc(stopped.why)}.
      Nothing of it runs, its key reads nothing, and messages to it wait until you start it again; its standing
      orders stay paused until you resume them.${stopped.reach ? ` ${esc(stopped.reach)}.` : ""}${host.knows_stop === false
        ? ` <b>Its host, ${esc(host.node)}, runs an older Hearthloom that doesn't know the stop</b> — update it.` : ""}</p>` : ""}
    ${lines.map((l) => `<div class="meta">${l}</div>`).join("")}
    ${orders}${report}${tasks}
    ${(a.approvals || []).length ? `<div class="roster-approvals">${approvalRows(a.approvals, { compact: true })}</div>` : ""}
    ${Number(a.approvals_total || 0) > (a.approvals || []).length
      ? `<div class="meta">and ${esc(Number(a.approvals_total) - (a.approvals || []).length)} more waiting for your OK (the newest are listed)</div>` : ""}
    <p class="meta roster-note" hidden></p>
  </div>`;
}

function rosterCard(a) {
  const link = `#/agents/${encodeURIComponent(a.id)}`;
  const running = a.running || [];
  const waiting = a.queued || [];
  const blocked = [...running, ...waiting].filter((t) => t.waiting);
  const orders = a.orders || [];
  const next = orders.filter((o) => o.next_run).map((o) => o.next_run).sort()[0];
  const blockedOrder = orders.find((o) => o.state === "waiting" || o.state === "failing");
  const waitsForOwner = ownerChecks(data.checks).some((i) => i.agent === a.name)
    || (data.digest?.needs_you || []).some((i) => i.agent === a.name || (i.from === a.name && i.kind !== "job") || i.writer === a.name);
  const blocker = a.approvals_total ? `Waiting on you: ${a.approvals_total} approval${a.approvals_total === 1 ? "" : "s"}`
    : waitsForOwner ? "Waiting on your decision" : blocked.length ? preview(blocked[0].waiting) : blockedOrder ? preview(blockedOrder.why || blockedOrder.state) : data.errors.includes("decisions") || data.errors.includes("checks") ? "Couldn't load owner decisions" : "";
  const needsOwner = a.approvals_total || waitsForOwner;
  const state = a.stopped ? ["tag-bad", "Stopped"] : running.length ? ["tag-ok", "Running"] : a.queued_total ? ["", "Queued"] : ["", a.connected_app ? "Connected" : "Idle"];
  return `<article class="card roster-card${needsOwner && !a.stopped ? " needs-you" : ""}" data-roster="${esc(a.id)}">
    <div class="roster-heading"><h2><a href="${link}">${esc(a.name)}</a></h2>
      ${a.stopped ? "" : `<button class="btn btn-quiet roster-stop">Stop…</button>`}</div>
    <p class="roster-state"><span class="zone-tag ${state[0]}">${state[1]}</span>${
      blocker ? `<span class="zone-tag ${needsOwner ? "tag-now" : ""}">${esc(blocker)}</span>` : ""}</p>
    <dl class="roster-facts">
      <dt>Role</dt><dd>${esc(a.charter ? preview(a.charter.role || orders.map((o) => o.name).join("; ") || "No role set", 100) : "Unlock the vault to see setup")}</dd>
      <dt>Last result</dt><dd>${a.last_report ? `<a href="${esc(a.last_report.link)}">${esc(preview(a.last_report.title, 85))}</a>` : "No report yet"}</dd>
      ${newestLine(a.id, a.newest_message)}
      <dt>Next</dt><dd>${a.connected_app ? "Never run by Hearthloom" : next ? esc(localTime(next)) : orders.length && orders.every((o) => !o.enabled) ? "Schedules paused" : "No timed run"}</dd>
      <dt>Host</dt><dd>${esc(a.host?.node || "Unknown host")} · ${LIVE[!!a.host?.live]}</dd>
    </dl>
    ${a.stopped?.reach ? `<p>${esc(a.stopped.reach)}</p>` : ""}
    ${a.host?.knows_stop === false ? `<p>Host needs an update to enforce Stop.</p>` : ""}
    <p class="meta roster-note" hidden></p>
  </article>`;
}

function wireRoster(body) {
  body.querySelectorAll("[data-roster]").forEach((card) => {
    const id = card.dataset.roster;
    const entry = (data.roster?.agents || []).find((a) => a.id === id) || {};
    const noteEl = card.querySelector(".roster-note");
    const note = (text) => { noteEl.hidden = false; noteEl.textContent = text; };
    const stop = card.querySelector(".roster-stop");
    if (stop) stop.onclick = async () => {
      const busy = (entry.running || []).length + Number(entry.queued_total ?? (entry.queued || []).length);
      const why = await confirmDanger({
        title: `Stop ${entry.name}?`,
        body: `${busy ? `Everything it's doing or has waiting ends now (${busy} task${busy === 1 ? "" : "s"}) — ${
          entry.depth === "full" || !entry.depth
            ? "a running task's process is stopped, with every process it started"
            : `Hearthloom drops what it handed ${entry.harness_label}, though a turn already there may run on until ${
              entry.harness_label} ends it`}, and nothing it already changed is undone. ` : ""}`
          + "Its standing orders pause, Ask can't hand it work, its key reads nothing, and messages to it wait — "
          + "until you start it again (that needs the vault open). Why, in a few words (optional):",
        action: "stop it",
        input: "why (optional)",
      });
      if (why === false) return;
      stop.disabled = true;
      try {
        const r = await apiPost("/v1/agents/stop", { id, why: typeof why === "string" ? why : "" });
        if (r.host_knows_stop === false) {
          note("Stopped here. Its host runs an older Hearthloom that doesn't know the stop — update it.");
        }
      } catch (err) { stop.disabled = false; note(`✗ ${err.message}`); return; }
      load();
    };
    const start = card.querySelector(".roster-start");
    if (start) start.onclick = async () => {
      start.disabled = true;
      try {
        await apiPost("/v1/agents/start", { id });
      } catch (err) { start.disabled = false; note(`✗ ${err.message}`); return; }
      load();
    };
  });
}

const agentViews = [["schedules", "Schedules"], ["messages", "Messages"], ["runs", "History"],
  ["recipes", "Recipes & tools"], ["connections", "Connected apps"], ["rules", "Rules for all agents"], ["add", "Add agent"]];

const decisionOffsets = () => routePath.split("/").slice(1, 3).concat([0, 0]).slice(0, 2)
  .map((n) => Number.isSafeInteger(Number(n)) && Number(n) >= 0 ? Number(n) : 0);
const decisionLink = (a, m) => `#/agents/decisions/${a}/${m}`;
function decisionPages(which, next) {
  const offsets = decisionOffsets();
  const current = offsets[which];
  const link = (offset) => decisionLink(...offsets.map((v, i) => i === which ? offset : v));
  return `<nav class="view-links" aria-label="${which ? "Held message" : "Approval"} pages">
    ${current ? `<a href="${link(Math.max(0, current - 25))}">Previous ${which ? "messages" : "approvals"}</a>` : ""}
    ${next != null ? `<a href="${link(next)}">More ${which ? "held messages" : "approvals"}</a>` : ""}</nav>`;
}

function paint() {
  const d = data;
  const body = view.querySelector("#agents-body");
  if (!body) return;
  const [part, tab = "work"] = routePath.split("/");
  const agents = (d.agents || []).map((e) => e.agent).concat(d.elsewhere || []);
  const restricted = `<p class="meta">Unlock the vault to see or change setup. Decisions and Stop remain available.</p>`;
  const failed = (name) => d.errors.includes(name);
  let content = "";
  if (!part) {
    const waiting = Number(d.digest?.counts?.needs_you || 0) + ownerChecks(d.checks).length;
    content = `${failed("decisions") || failed("checks") ? `<div data-load-error="decisions"></div>`
      : `<p class="meta agents-lead">${waiting ? `<a class="zone-tag tag-now" href="#/agents/decisions">${waiting} need${waiting === 1 ? "s" : ""} your decision</a> ` : ""}Set up your agents here. What they're working on is on your <a href="#/desk">Desk</a>.</p>`}
      <section class="zone zone-agents">${zoneHead("agents", "Your agents", { count: (d.roster?.agents || []).length })}
      ${failed("roster") ? `<div data-load-error="roster"></div>`
        : `<div class="roster-grid">${(d.roster?.agents || []).map(rosterCard).join("")}</div>` + (d.roster?.agents?.length ? "" : `<p>No agents yet. Choose Add agent.</p>`)}</section>`;
  } else if (part === "decisions") {
    const boardItems = (d.digest?.needs_you || []).filter((i) => ["held_entry", "proposal"].includes(i.kind));
    content = `<h2 class="section-title">Needs your decision</h2>
      <h3>Suggested tasks</h3>
      ${failed("suggested tasks") ? `<div data-load-error="suggested tasks"></div>` : (d.jobs || []).length
        ? `<ul class="summary-list">${d.jobs.map(jobCard).join("")}</ul>` : `<p class="meta">No suggested tasks waiting.</p>`}
      <h3>Action approvals</h3>
      ${failed("approvals") ? `<div data-load-error="approvals"></div>` : approvalRows(d.approvals || [])}
      ${decisionPages(0, d.approvals_next)}
      <h3>Held messages</h3>
      ${failed("held messages") ? `<div data-load-error="held messages"></div>` : heldMessageRows(d.held_messages || []) || `<p class="meta">No messages waiting.</p>`}
      ${decisionPages(1, d.messages_next)}
      <h3>Board entries</h3>
      ${!d.locked ? failed("boards") ? `<div data-load-error="boards"></div>`
        : (d.waiting_boards || []).map((b) => `<p><a href="#/notes/${encodeURIComponent(b.board.id)}">${esc(b.board.title || b.board.name)} · ${b.held} held · ${b.proposals} proposals</a></p>`).join("") || `<p class="meta">No board entries waiting.</p>`
        : failed("decisions") ? `<div data-load-error="decisions"></div>` : boardItems.map((i) => `<p><a href="${esc(i.link)}">${esc(decisionLine(i))}</a></p>`).join("")}
      <a class="section-link" href="#/notes">All boards in Notes</a>
      <h3>Checks to answer</h3>
      ${failed("checks") ? `<div data-load-error="checks"></div>` : checksCard(true) || `<p class="meta">No checks waiting.</p>`}`;
  } else if (part === "messages") {
    // what agents told you shows without the vault (the server leaves out what is in it)
    content = logSection("", d.roster?.agents || []) + (d.locked ? "" : `<details class="agent-inbox"><summary>Between your agents and you${
      d.unread ? ` <span class="zone-tag tag-now">${Number(d.unread)} unread</span>` : ""}</summary>${
      failed("messages") ? `<div data-load-error="messages"></div>` : messagesCard()}</details>`);
  } else if (d.locked && agentViews.some(([key]) => key === part)) {
    content = restricted;
  } else if (part === "schedules") {
    content = failed("schedules") ? `<div data-load-error="schedules"></div>` : `<p class="meta">Work an agent does on a schedule or trigger, under its own access and rules.</p>` + (agents.filter((a) => !harnessOf(a.harness).connected_app)
      .map((a) => `<h2 class="section-title">${esc(a.name)}</h2>${ordersSection(a)}`).join("") || `<p>No agents with schedules.</p>`);
  } else if (part === "runs") {
    content = `${activity()}<h2 class="section-title">Checks</h2>${failed("checks") ? `<div data-load-error="checks"></div>` : checksCard()}`;
  } else if (part === "recipes") {
    content = `${failed("recipes") ? `<div data-load-error="recipes"></div>` : recipesCard()}
      <h2 class="section-title">Tools</h2>${failed("tools") ? `<div data-load-error="tools"></div>` : toolsCard()}
      ${failed("ember contributions") ? `<div data-load-error="ember contributions"></div>` : ""}
      <h2 class="section-title">Fetch first, then act</h2>${chainCard()}`;
  } else if (part === "connections") {
    content = failed("connected apps") ? `<div data-load-error="connected apps"></div>` : connectionsSection(d.connections, d.compartment_choices);
  } else if (part === "rules") {
    content = rules();
  } else if (part === "add") {
    content = addAgent();
  } else {
    const a = (d.roster?.agents || []).find((a) => a.id === part);
    const entry = (d.agents || []).find((e) => e.agent.id === part);
    ui.openAgent = part;
    const tabs = [["work", "Overview"], ["results", "Results"], ["messages", "Messages"],
      // Hearthloom never runs a connected app: it is told things in its own app
      ...(a?.connected_app ? [] : [["memory", "Memory"]]), ["access", "Access & rules"], ["setup", "Setup"]];
    content = `<nav class="view-links" aria-label="Agent detail">${tabs.map(([key, label]) =>
      `<a href="#/agents/${encodeURIComponent(part)}/${key}" ${key === tab ? 'aria-current="page"' : ""}>${label}</a>`).join("")}</nav>`;
    if (!a) content += failed("roster") ? `<div data-load-error="roster"></div>` : `<p>This agent is no longer listed. <a href="#/agents">All agents</a></p>`;
    else if (tab === "work") content += `${rosterDetail(a)}<a class="section-link" href="#/agents/schedules">Schedules</a>
      <a class="section-link" href="#/agents/recipes">Assign work with a recipe or fetch, then act</a>`;
    else if (tab === "results") content += d.locked ? restricted : `${activity(part)}${failed("checks") ? `<div data-load-error="checks"></div>` : checksCard(false, a.name)}`;
    else if (tab === "messages") content += `<h2 class="section-title">${esc(a.name)}</h2>${a.connected_app ? "" : placeSection(part)}` + (d.locked ? "" : commsSection((entry || (d.elsewhere || []).find((e) => e.id === part))?.comms, part)) + logSection(part);
    else if (d.locked) content += restricted;
    else if ((entry && harnessOf(entry.agent.harness).connected_app) || (tab === "memory" && a.connected_app)) content += `<a href="#/agents/connections">Open Connected apps to change this connection</a>`;
    else if (tab === "memory") content += `<h2 class="section-title">${esc(a.name)}</h2>${memorySection(part)}`;
    else if (entry && (failed("boards") || failed("messages"))) content += `<div data-load-error="agent access"></div>`;
    else if (entry) content += `${tab === "setup" ? `<p class="meta">This machine: <b id="agent-node-name">${esc(d.node?.name || "")}</b>
      <button class="linkish" id="agent-node-rename">Rename machine</button></p>` : ""}${agentCard(entry)}`;
    else {
      const remote = (d.elsewhere || []).find((e) => e.id === part);
      content += remote ? `<div class="card" data-elsewhere="${esc(part)}"><h2>${esc(remote.name)}</h2>
        <p>Hosted on ${esc(remote.node)}. Open that host for runtime setup and access changes.</p>
        ${charterSection(part, remote.charter, remote.harness)}
        ${d.peer ? `<button class="btn btn-quiet agent-move-here">Move to this machine</button>` : ""}
        <p class="meta agent-status" hidden></p></div>` : restricted;
    }
  }
  const heading = agentViews.find(([key]) => key === part)?.[1];
  const keptGroups = retainGroups(body);
  const draw = () => { body.innerHTML = (heading ? `<h2 class="section-title">${esc(heading)}</h2>` : "") + content; };
  if (part === "decisions") drawJobs(body, draw, { api, apiPost, answered: load });
  else draw();
  body.querySelectorAll("[data-load-error]").forEach((el) => loadError(el, el.dataset.loadError, load));
  body.querySelectorAll("[data-agent-tab]").forEach((el) => { el.hidden = el.dataset.agentTab !== tab; });
  restoreGroups(body, keptGroups);
  wire(body);
  wireDirty(body);
  wireLog(body, { api, when: localTime });
  wireComms(body, { apiPost });
  wirePlaces(body, { api, apiPost });
  wireMemory(body, { api, apiPost });
  if (part === "connections" && !d.locked && !failed("connected apps")) wireConnections(body, { api, apiPost, confirmDanger,
    list: d.connections, reload: (fetch) => fetch ? load() : paint() });
  wireRecipes(body);
  if (d.tools) wireTools(body);
}

/* ————— agent recipes (0.5.102) —————
   A recipe is a note you write: a ---recipe block of fields, what it asks
   for and its checks, then what the agent is to do. Fill in its fields and
   draft: the draft shows everything a run would make — the agent and why,
   what it will be told (characters you couldn't see marked), what each kind
   of action meets under that agent's rules — and makes nothing. "Make it"
   makes exactly that, decided like any task. A recipe grants nothing. */
const RECIPE_SKELETON = `---recipe
summary: What this recipe is for, in one line.
needs: read, files
field: repo | Repository folder | text
check: file report.md
check: owner Did the report cover what you wanted?
report: what it found
schedule: weekly mon 09:00
---
Look at the repository at {{repo}} and write report.md with what you find.`;

const fieldInput = (f, value) => {
  const v = esc(value ?? "");
  const name = `data-field="${esc(f.key)}"`;
  if (f.kind === "choice") {
    return `<select ${name}>${(f.optional ? [""] : []).concat(f.options || []).map((o) =>
      `<option value="${esc(o)}"${o === value ? " selected" : ""}>${esc(o)}</option>`).join("")}</select>`;
  }
  if (f.kind === "longtext") return `<textarea ${name} rows="3">${v}</textarea>`;
  const type = f.kind === "number" ? "number" : f.kind === "date" ? "date" : "text";
  return `<input type="${type}" ${name} value="${v}">`;
};

function draftView(d) {
  const chips = (d.decisions || []).map((x) => `<span class="chip" title="${esc(x.why || "")}">${esc(CLASS_LABEL[x.class] || x.class)}:
    ${esc(MODE_LABEL[x.decision] || x.decision)}</span>`).join(" ");
  const checks = (d.checks || []).map((c) => c.kind === "script"
    ? `<li>the script <code>${esc(c.path)}</code> at ${esc((c.commit || "").slice(0, 12))} passes — run in a sandbox that reads the folder, writes none of it, and has no network</li>`
    : c.kind === "file"
    ? `<li>the file <code>${esc(c.path)}</code> is there and not empty${c.any_age ? " (a file already there counts too)" : ", and written since the task was made"}, when it's done</li>`
    : `<li>you're asked: ${esc(c.question)}</li>`).join("");
  const order = d.order ? `<p class="meta">a standing order <b>${esc(d.order.name)}</b>${d.order.schedule
    ? `, ${esc(d.order.schedule.kind === "hours" ? `every ${d.order.schedule.every} hours`
      : d.order.schedule.kind === "weekly" ? `weekly on ${d.order.schedule.day} at ${d.order.schedule.at}`
      : `daily at ${d.order.schedule.at}`)}` : ", run only when you start it"}${d.order.report ? `; it reports ${esc(d.order.report)}` : ""}</p>` : "";
  return `<div class="agent-draft">
    <p class="meta">goes to <b>${esc(d.agent?.name)}</b> — ${esc(d.agent?.why)}</p>
    ${d.hidden ? `<p class="meta"><b>${d.hidden} character${d.hidden > 1 ? "s" : ""} you couldn't see</b>, marked below.</p>` : ""}
    ${shownBlock("what it will be told", d.objective_shown || "")}
    <p class="meta">what each kind of action meets under its rules: ${chips}</p>
    ${d.refused ? `<p class="meta"><b>Its rules never allow this</b> (${esc(d.refused)}): nothing can be made from it.</p>` : ""}
    ${(d.missing || []).length ? `<p class="meta"><b>It isn't given what this recipe needs</b>, so nothing can be made
      until it is (tools and skills, below): ${(d.missing || []).map(esc).join("; ")}</p>` : ""}
    ${checks ? `<p class="meta">checks, fixed when it's made:</p><ul class="meta">${checks}</ul>` : ""}
    ${order}
    ${(d.notes || []).map((n) => `<p class="meta">${esc(n)}</p>`).join("")}
  </div>`;
}

function recipeForm(r) {
  const input = ui.recipeInput[r.id] || {};
  // a connected app takes no runs: Hearthloom never runs it
  const agents = [...(data.agents || []).map((e) => e.agent), ...(data.elsewhere || [])]
    .filter((a) => a.enabled && !harnessOf(a.harness).connected_app);
  const draft = ui.recipeDraft?.recipe?.id === r.id ? ui.recipeDraft : null;
  return `<div class="recipe-form">
    ${(r.fields || []).map((f) => `<label class="meta agent-field" style="display:block">${esc(f.label)}${f.optional ? " (optional)" : ""}
      ${fieldInput(f, (input.fields || {})[f.key])}</label>`).join("")}
    <div class="searchbar" style="flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">agent <select data-recipe-agent>
        <option value="">${r.agent ? `as the recipe asks (${esc(r.agent)})` : "the best fit"}</option>
        ${agents.map((a) => `<option value="${esc(a.id)}"${input.agent === a.id ? " selected" : ""}>${esc(a.name)}</option>`).join("")}</select></label>
      <label class="meta"><input type="radio" name="recipe-as-${esc(r.id)}" value="task"${input.order ? "" : " checked"}> one task now</label>
      <label class="meta"><input type="radio" name="recipe-as-${esc(r.id)}" value="order"${input.order ? " checked" : ""}> a standing order</label>
      <label class="meta agent-field" style="flex:1">order's name <input data-recipe-name value="${esc(input.name || "")}" placeholder="${esc(r.title)}"></label>
    </div>
    <button class="btn btn-quiet recipe-draft">draft</button>
    ${draft ? `${draftView(draft)}${draft.refused || (draft.missing || []).length ? "" : `<button class="btn recipe-run">make it</button>`}` : ""}
  </div>`;
}

// One of an ember's recipes or skills (0.5.102): its publisher's words,
// read in full before it's adopted at that text. Only an adopted one
// reaches an agent; a task from it asks before every action unless it's
// signed with your own publisher key.
const itemOf = (r) => r.id.slice(`ember:${r.ember}:`.length);
// adopting sends the digest of the text shown: the node refuses it if the
// text changed since (an update landed while it was on screen)
function adoptControls(ember, kind, item, adopted, text, digest) {
  return adopted
    ? `<button class="btn btn-quiet contribution-adopt" data-ember="${esc(ember)}" data-kind="${esc(kind)}"
        data-item="${esc(item)}" data-adopt="0">let go</button>`
    : `<details class="meta"><summary>read it to adopt it</summary><pre>${marked(text || "")}</pre>
        <button class="btn contribution-adopt" data-ember="${esc(ember)}" data-kind="${esc(kind)}"
          data-item="${esc(item)}" data-digest="${esc(digest || "")}" data-adopt="1">adopt this text</button></details>`;
}
function skillsCard() {
  const skills = (data.contributions || []).filter((c) => c.kind === "skill");
  if (!skills.length) return "";
  return `<h2 class="section-title" style="margin-top:var(--s4)">skills from your embers</h2>
    ${skills.map((s) => `<div class="card"><div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <b>${esc(s.title)}</b><span class="meta">from ${esc(s.ember)}${s.owners_own ? " · signed with your own key" : ""}
      · ${s.adopted ? "adopted" : "not adopted"}</span></div>
      ${adoptControls(s.ember, "skill", s.item, s.adopted, s.body, s.digest)}
      ${s.adopted ? skillHandTo(`${s.ember}:${s.item}`) : ""}</div>`).join("")}`;
}
// which Claude Code agents' runs get an adopted skill, and handing it on
function skillHandTo(id) {
  const agents = (data.tools?.agents || []).filter((a) => a.takes_skills);
  if (!agents.length) return "";
  return `<div class="tend-actions" style="flex-wrap:wrap">${agents.map((a) => {
    const has = (a.skills || []).includes(id);
    return `<button class="btn btn-quiet skill-grant" data-for-agent="${esc(a.id)}" data-skill="${esc(id)}"
      data-grant="${has ? "0" : "1"}">${has ? `${esc(a.name)}'s runs get it · take back` : `hand to ${esc(a.name)}'s runs`}</button>`;
  }).join("")}</div>`;
}

/* ————— tool servers (0.5.102, agents/tools.rs): programs Hearthloom starts
   for a Claude Code or Codex agent's run, every call decided by Hearthloom under the
   kinds of action you declare, its result fenced and the task tainted ————— */
function toolsCard() {
  const t = data.tools || {};
  const agents = t.agents || [];
  const servers = (t.servers || []).map((row) => {
    const s = row.server;
    const grants = agents.map((a) => {
      const g = (a.tools || []).find((x) => x.server === s.name);
      return g
        ? `<details class="meta"><summary>granted to <b>${esc(a.name)}</b> — ${g.tools.length} tool${g.tools.length === 1 ? "" : "s"}</summary>
            <ul class="meta">${g.tools.map((x) => `<li><code>${esc(x.name)}</code> — ${esc(x.description || "")}
              ${x.input_schema ? `<details><summary>what it takes</summary><pre>${esc(x.input_schema)}</pre></details>` : ""}</li>`).join("")}</ul>
            <button class="btn btn-quiet tool-grant" data-for-agent="${esc(a.id)}" data-server="${esc(s.name)}" data-grant="0">take it back</button></details>`
        : `<button class="btn btn-quiet tool-grant" data-for-agent="${esc(a.id)}" data-server="${esc(s.name)}" data-grant="1">grant to ${esc(a.name)}</button>`;
    }).join(" ");
    return `<div class="card"><div class="task-row" style="align-items:baseline; flex-wrap:wrap">
        <b>${esc(s.name)}</b><code class="meta">${esc([s.command, ...(s.args || [])].join(" "))}</code>
        <button class="btn btn-quiet tool-remove" data-server="${esc(s.name)}">remove</button></div>
      <p class="meta">each call counts as ${(row.decided_as || []).map((c) => esc(CLASS_LABEL[c] || c)).join(", ")}
        and is decided by your rules · ${row.sandboxed
          ? `inside the sandbox${s.network ? ", with the network" : ", no network"}${s.writes_workdir ? ", may write in the working folder" : ""}`
          : "<b>outside any sandbox</b>: it runs as your account does"}${s.one_at_a_time ? " · one task at a time" : ""}</p>
      ${agents.length ? `<div class="tend-actions" style="flex-wrap:wrap">${grants}</div>`
        : `<p class="meta">Only Claude Code and Codex agents use tool servers through Hearthloom.</p>`}</div>`;
  }).join("");
  const classes = Object.keys(CLASS_LABEL).map((c) => `<label class="meta"><input type="checkbox" data-tool-class="${esc(c)}"> ${esc(CLASS_LABEL[c])}</label>`).join(" ");
  return `<div class="card"><p class="meta">A tool server is a program Hearthloom starts for an agent's run (an MCP
      server over stdio). The run sees only the tools you granted, as they were when you granted them; Hearthloom decides
      every call by your rules under the kinds of action you say it is (none: "anything else"), and what it answers is
      treated as words you didn't write — from then on the task asks before every action.${t.sandbox && !t.sandbox.sandbox
        ? ` <b>This machine has no sandbox</b> (${esc(t.sandbox.why || "")}): every server runs outside one.` : ""}</p></div>
    ${servers}
    <details class="card"><summary class="meta">add a tool server…</summary>
      <label class="meta agent-field" style="display:block">name <input id="tool-new-name" placeholder="tests"></label>
      <label class="meta agent-field" style="display:block">program (its full path) <input id="tool-new-command" placeholder="/usr/local/bin/my-mcp-server"></label>
      <label class="meta agent-field" style="display:block">arguments, one per line <textarea id="tool-new-args" rows="3" style="width:100%; font-family:var(--mono)"></textarea></label>
      <p class="meta">its calls count as: ${classes}</p>
      <label class="meta"><input type="checkbox" id="tool-new-network"> it may reach the network</label>
      <label class="meta"><input type="checkbox" id="tool-new-workdir"> it may write in the agent's working folder</label>
      <label class="meta"><input type="checkbox" id="tool-new-one"> one task at a time</label>
      <label class="meta"><input type="checkbox" id="tool-new-outside"> run it outside the sandbox (its calls then count as "anything else" too)</label>
      <div class="tend-actions"><button class="btn" id="tool-new-save">add it</button></div></details>
    <p class="meta" id="tools-note" hidden></p>`;
}

function wireTools(body) {
  const say = (text) => {
    const note = body.querySelector("#tools-note") || body.querySelector("#recipe-note");
    if (note) { note.hidden = false; note.textContent = text; }
  };
  const servers = () => ((data.tools || {}).servers || []).map((r) => r.server);
  const save = async (list, done) => {
    await apiPost("/v1/agents/tools", { servers: list });
    await load();
    say(done);
  };
  body.querySelector("#tool-new-save")?.addEventListener("click", async (ev) => {
    ev.target.disabled = true;
    const s = {
      name: body.querySelector("#tool-new-name").value.trim(),
      command: body.querySelector("#tool-new-command").value.trim(),
      args: body.querySelector("#tool-new-args").value.split("\n").map((a) => a.trim()).filter(Boolean),
      classes: [...body.querySelectorAll("[data-tool-class]:checked")].map((c) => c.dataset.toolClass),
      network: body.querySelector("#tool-new-network").checked,
      writes_workdir: body.querySelector("#tool-new-workdir").checked,
      one_at_a_time: body.querySelector("#tool-new-one").checked,
      sandbox: !body.querySelector("#tool-new-outside").checked,
    };
    try {
      await save([...servers().filter((x) => x.name !== s.name), s], `✓ added ${s.name} — grant it to an agent below`);
    } catch (e) {
      ev.target.disabled = false;
      say(`couldn't add it: ${e.message}`);
    }
  });
  body.querySelectorAll(".tool-remove").forEach((btn) => btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      await save(servers().filter((x) => x.name !== btn.dataset.server), `✓ removed ${btn.dataset.server}`);
    } catch (e) {
      btn.disabled = false;
      say(`couldn't remove it: ${e.message}`);
    }
  }));
  body.querySelectorAll(".tool-grant").forEach((btn) => btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      const res = await apiPost("/v1/agents/tools/grant", {
        agent: btn.dataset.forAgent, server: btn.dataset.server, grant: btn.dataset.grant === "1",
      });
      await load();
      say(btn.dataset.grant === "1"
        ? `✓ granted ${btn.dataset.server}, with ${(res.tools || []).length} tool(s) as they are now${(res.left_out || []).length
          ? ` (left out, names Hearthloom can't offer: ${res.left_out.join(", ")})` : ""}`
        : `✓ took ${btn.dataset.server} back`);
    } catch (e) {
      btn.disabled = false;
      say(`couldn't change it: ${e.message}`);
    }
  }));
  body.querySelectorAll(".skill-grant").forEach((btn) => btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      await apiPost("/v1/agents/skills/grant", {
        agent: btn.dataset.forAgent, skill: btn.dataset.skill, grant: btn.dataset.grant === "1",
      });
      await load();
      say(btn.dataset.grant === "1" ? "✓ its runs get the skill (a publisher's skill makes them ask before every action)" : "✓ taken back");
    } catch (e) {
      btn.disabled = false;
      say(`couldn't change it: ${e.message}`);
    }
  }));
}
function recipesCard() {
  const rows = (data.recipes || []).map((r) => {
    if (r.ember && !r.problem) {
      const from = `<p class="meta">from the ember <b>${esc(r.ember)}</b> — ${r.owners_own
        ? "signed with your own publisher key: your own words"
        : "its publisher's words: a task from it asks before every action"} · ${r.adopted ? "adopted" : "not adopted"}</p>`;
      const open = ui.recipeOpen === r.id;
      return `<div class="card recipe" data-recipe="${esc(r.id)}">
        <div class="task-row" style="align-items:baseline; flex-wrap:wrap"><b>${esc(r.title)}</b>
          <span class="meta">${esc(r.summary || "")}</span>
          ${r.adopted ? `<button class="btn btn-quiet recipe-use">${open ? "close" : "use…"}</button>` : ""}</div>
        ${from}${adoptControls(r.ember, "recipe", itemOf(r), r.adopted, r.text, r.digest)}
        ${open && r.adopted ? recipeForm(r) : ""}</div>`;
    }
    if (r.problem) {
      return `<div class="card recipe" data-recipe="${esc(r.id)}"><b>${esc(r.title)}</b>
        <p class="meta">This recipe can't be read: ${esc(r.problem)}. Fix it in Notes.</p></div>`;
    }
    const open = ui.recipeOpen === r.id;
    const n = (r.checks || []).length;
    return `<div class="card recipe" data-recipe="${esc(r.id)}">
      <div class="task-row" style="align-items:baseline; flex-wrap:wrap"><b>${esc(r.title)}</b>
        <span class="meta">${esc(r.summary || "")}</span>
        <button class="btn btn-quiet recipe-use">${open ? "close" : "use…"}</button></div>
      <p class="meta">asks for: ${(r.needs || []).map((c) => esc(CLASS_LABEL[c] || c)).join(", ") || "nothing it names"}${
        n ? ` · ${n} check${n > 1 ? "s" : ""}` : ""}${r.schedule ? " · suggests a schedule" : ""}</p>
      ${open ? recipeForm(r) : ""}</div>`;
  }).join("");
  const create = ui.recipeNew ? `<div class="card">
      <label class="meta agent-field" style="display:block">title <input id="recipe-new-title" placeholder="Weekly dependency check"></label>
      <textarea id="recipe-new-body" rows="12" style="width:100%; font-family:var(--mono)">${esc(RECIPE_SKELETON)}</textarea>
      <label class="meta"><input type="checkbox" id="recipe-new-private"> keep it in the vault</label>
      <div class="tend-actions"><button class="btn" id="recipe-new-save">save</button>
        <button class="btn btn-quiet" id="recipe-new-cancel">cancel</button></div></div>`
    : `<button class="btn btn-quiet" id="recipe-new">new recipe…</button>`;
  return `${rows || `<p class="meta">No recipes yet. A recipe is a task or standing order you fill in each time:
    fields, what it asks for, how to check the work. Only you write them.</p>`}
    ${create}<p class="meta" id="recipe-note" hidden></p>${skillsCard()}`;
}

/* ————— checks (0.5.102): what a run was to leave, answered by its host
   when it ends; the questions are yours. A run's own report never answers
   one. */
const VERDICT = { passed: "passed", failed: "failed", waiting: "checks pending", unknown: "couldn't all be told" };
function checksCard(pendingOnly = false, agent = null) {
  return (data.checks || []).filter((t) => (!agent || t.agent === agent) && (!pendingOnly || ownerChecks([t]).length)).map((t) => {
    const c = t.checks || {};
    const ended = ["done", "failed", "cancelled", "refused"].includes(t.status);
    const items = (c.checks || []).map((x) => {
      const said = x.answered ? (x.passed === true ? "✓" : x.passed === false ? "✗" : "?") : "…";
      if (x.check.kind === "owner") {
        const ask = !x.answered && ended && t.status === "done"
          ? `<button class="btn btn-quiet check-answer" data-task="${esc(t.id)}" data-index="${x.index}" data-passed="1">yes</button>
             <button class="btn btn-quiet check-answer" data-task="${esc(t.id)}" data-index="${x.index}" data-passed="0">no</button>` : "";
        return `<li>${said} ${esc(x.check.question)} ${ask}</li>`;
      }
      return `<li>${said} <code>${esc(x.check.path)}</code>${x.note ? ` — ${esc(x.note)}` : ""}</li>`;
    }).join("");
    return `<div class="card"><div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <b>${esc(t.agent || "an agent")}</b><span class="meta">${esc(t.status)}${c.recipe ? ` · from ${esc(c.recipe.title)}` : ""}</span>
      <span class="chip">${esc(VERDICT[c.verdict] || c.verdict || "")}</span></div>
      <p class="meta">${marked((t.request || "").split("\n")[0].slice(0, 160))}</p>
      <ul class="meta">${items}</ul></div>`;
  }).join("");
}

function wireRecipes(body) {
  // the page redraws after a run or a save: find the note each time
  const say = (text) => {
    let note = body.querySelector("#recipe-note");
    if (!note) { note = document.createElement("p"); note.className = "meta"; note.id = "recipe-note"; body.appendChild(note); }
    note.hidden = false; note.textContent = text;
  };
  const readInput = (card, id) => {
    const fields = {};
    card.querySelectorAll("[data-field]").forEach((el) => { fields[el.dataset.field] = el.value; });
    const as = card.querySelector(`input[name="recipe-as-${CSS.escape(id)}"]:checked`);
    const input = {
      fields,
      agent: card.querySelector("[data-recipe-agent]")?.value || null,
      order: as?.value === "order",
      name: card.querySelector("[data-recipe-name]")?.value || null,
      tz: Intl.DateTimeFormat().resolvedOptions().timeZone,
    };
    ui.recipeInput[id] = input;
    return input;
  };
  body.querySelectorAll(".card.recipe").forEach((card) => {
    const id = card.dataset.recipe;
    card.querySelector(".recipe-use")?.addEventListener("click", () => {
      ui.recipeOpen = ui.recipeOpen === id ? null : id;
      ui.recipeDraft = null;
      paint();
    });
    // what's run is what was drafted: a change after the draft asks for a
    // new one (the server refuses a run whose draft differs now)
    const stale = () => {
      const run = card.querySelector(".recipe-run");
      if (run && !run.disabled) { run.disabled = true; run.textContent = "changed — draft it again"; }
    };
    card.querySelectorAll("input, select, textarea").forEach((el) => {
      el.addEventListener("input", stale);
      el.addEventListener("change", stale);
    });
    card.querySelector(".recipe-draft")?.addEventListener("click", async () => {
      const input = readInput(card, id);
      try {
        ui.recipeDraft = await apiPost(`/v1/agents/recipes/${encodeURIComponent(id)}/draft`, input);
        ui.recipeDrafted = input;
        paint();
      } catch (e) {
        ui.recipeDraft = null;
        paint();
        say(`couldn't draft it: ${e.message}`);
      }
    });
    card.querySelector(".recipe-run")?.addEventListener("click", async (ev) => {
      ev.target.disabled = true;
      const d = ui.recipeDraft;
      const input = {
        ...(ui.recipeDrafted || readInput(card, id)),
        expect_digest: d?.recipe?.digest ?? null,
        expect_objective: d?.objective ?? null,
        expect_agent: d?.agent?.id ?? null,
      };
      try {
        const res = await apiPost(`/v1/agents/recipes/${encodeURIComponent(id)}/run`, input);
        ui.recipeOpen = null;
        ui.recipeDraft = null;
        await load();
        say(res.order ? `✓ made the standing order ${res.order.order?.name || ""}` : "Handed to the agent. Open Runs to follow it.");
      } catch (e) {
        ev.target.disabled = false;
        say(`couldn't make it: ${e.message}`);
      }
    });
  });
  body.querySelector("#recipe-new")?.addEventListener("click", () => { ui.recipeNew = true; paint(); });
  body.querySelector("#recipe-new-cancel")?.addEventListener("click", () => { ui.recipeNew = false; paint(); });
  body.querySelector("#recipe-new-save")?.addEventListener("click", async () => {
    try {
      await apiPost("/v1/agents/recipes", {
        title: body.querySelector("#recipe-new-title").value,
        body: body.querySelector("#recipe-new-body").value,
        private: body.querySelector("#recipe-new-private").checked,
      });
      ui.recipeNew = false;
      await load();
      say("✓ saved — it's a note too, so you can change it in Notes");
    } catch (e) {
      say(`couldn't save it: ${e.message}`);
    }
  });
  body.querySelectorAll(".contribution-adopt").forEach((btn) => btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      await apiPost(`/v1/plugins/${encodeURIComponent(btn.dataset.ember)}/adopt`, {
        kind: btn.dataset.kind, item: btn.dataset.item, adopt: btn.dataset.adopt === "1",
        digest: btn.dataset.digest || null,
      });
      await load();
      say(btn.dataset.adopt === "1" ? "✓ adopted at this text" : "✓ let go — it reaches no agent now");
    } catch (e) {
      btn.disabled = false;
      say(`couldn't change it: ${e.message}`);
    }
  }));
  body.querySelectorAll(".check-answer").forEach((btn) => btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      await apiPost(`/v1/agents/tasks/${encodeURIComponent(btn.dataset.task)}/checks`,
        { index: Number(btn.dataset.index), passed: btn.dataset.passed === "1" });
      await load();
    } catch (e) {
      btn.disabled = false;
      say(`couldn't record it: ${e.message}`);
    }
  }));
}

/* ————— what an agent is for (its charter, v75) —————
   Role and strengths are what Ask reads to pick an agent; the budget
   alerts at 80% and 100% (and can hold its new tasks); read commands are
   the commands a Claude Code or Codex agent may run as "reading". Ask uses
   an agent only when its switch is on. It follows the agent to any of
   your machines. */
function charterSection(id, c = {}, harness) {
  const lines = (list) => (list || []).join("\n");
  // subscription runs count at what the same tokens would cost through the
  // API: an estimate, shown apart
  const sub = Number(c.spent_subscription_usd || 0);
  const spent = c.budget_usd != null && c.spent_usd != null
    ? ` — $${Number(c.spent_usd).toFixed(2)} so far this month${sub > 0
      ? `, of which $${sub.toFixed(2)} estimated (subscription)` : ""}` : "";
  return `
    <div class="agent-charter" data-charter-id="${esc(id)}">
      <div class="meta" style="margin-top:var(--s3)"><b>What it's for</b> — its charter. Ask reads the role and
        strengths to choose an agent; it follows the agent to any of your machines.</div>
      <label class="meta" style="display:block; margin-top:var(--s1)">
        <input type="checkbox" class="charter-ask" ${c.ask_may_use ? "checked" : ""}>
        <b>Ask may use this agent</b> — when off, Ask never hands it work (a request that names it is refused
        and says so). New agents start off.</label>
      <div class="searchbar" style="flex-wrap:wrap; align-items:end">
        <label class="meta agent-field">role — one line
          <input class="charter-role" value="${esc(c.role || "")}" maxlength="160" placeholder="e.g. keeps the docs folder current"></label>
        <label class="meta agent-field">good at — one per line
          <textarea class="charter-strengths" rows="3" placeholder="release notes&#10;API reference">${esc(lines(c.strengths))}</textarea></label>
      </div>
      <div class="searchbar" style="flex-wrap:wrap; align-items:end">
        <label class="meta">monthly budget $<input class="charter-budget" type="number" min="0" step="1"
          value="${c.budget_usd ?? ""}" placeholder="none" style="width:6em"></label>
        <label class="meta"><input type="checkbox" class="charter-pause" ${c.pause_at_budget ? "checked" : ""}>
          hold its new tasks once the budget is used</label>
      </div>
      <details class="meta"><summary>You're told at 80% and at 100%${esc(spent)}</summary>Runs on a Claude subscription count at what the
        same tokens would cost through the API — estimated (subscription), from what each run reported; the
        subscription itself isn't charged more, and its own limits still apply.</details>
      ${harnessOf(harness).envelope ? `
      <label class="meta agent-field" style="display:block">commands that count as reading — one per line
        <textarea class="charter-reads" rows="3" placeholder="git log&#10;git status&#10;cargo tree">${esc(lines(c.read_commands))}</textarea></label>
      <details class="meta"><summary>What counts</summary>A command that is one of these, read as plain words — no pipes, chaining, redirection,
        variables or wildcards — is judged as "Look things up" instead of "Change files & run commands", when nothing
        about it crosses the agent's envelope. Only the whole line counts, word for word — never the line with more
        words after it, since any word can make a reading command write: an option
        (<code>git log --output=notes.md</code>), an output file (<code>uniq in.txt out.txt</code>), a name a
        subcommand creates (<code>git branch new</code>), a script (<code>sed -n 'w out.txt'</code>). So write each
        command whole, options and arguments included (<code>git log --oneline -20</code>).</details>` : ""}
      <button class="btn btn-quiet charter-save">save what it's for</button>
      <p class="meta charter-note" hidden></p>
    </div>`;
}

/* ————— where a Claude Code or Codex agent runs (its envelope, v75) —————
   Node-local: the network it may reach, the folders it may write besides
   its working folder, the run secrets its runs get, and Claude Code's own
   sandbox (Codex's is always on: no switch). What this machine can't hold is said plainly, and decisions
   treat it as not held. */
const NETWORK = {
  none: ["none", "no host at all; its web tools are refused"],
  allowlist: ["only these hosts", "the hosts listed below"],
  open: ["open", "any host"],
};

function envelopeSection(entry) {
  const v = entry.envelope;
  if (!v) return "";
  const e = v.envelope || {};
  const secrets = new Set(e.secrets || []);
  const all = [...new Set([...(data.run_secrets || []), ...(e.secrets || [])])].sort();
  const enf = v.enforcement || {};
  const radio = (key) => `<label class="meta">
    <input type="radio" name="env-net-${esc(entry.agent.id)}" class="env-network" value="${key}" ${e.network === key ? "checked" : ""}>
    <span><b>${esc(NETWORK[key][0])}</b> — ${esc(NETWORK[key][1])}</span></label>`;
  return `
    <div class="agent-envelope">
      <div class="meta" style="margin-top:var(--s3)"><b>Where it runs</b>
        <details><summary>How its envelope works</summary>Approvals
        cover what crosses it: a command that stays inside is judged by what it does; one that could reach a host
        or a folder outside it is judged as using websites or changing files, and a file edit aimed outside the
        working folder and the folders below is judged as "anything else". A task already running keeps the
        envelope it started with: a change here holds from its next run.</details></div>
      ${(enf.notes || []).map((n) => `<p class="agent-hidden">⚠ ${esc(n)}</p>`).join("")}
      <p class="meta">working folder: ${v.workdir ? `<code>${esc(v.workdir)}</code>` : `<a href="#/agents/${encodeURIComponent(entry.agent.id)}/setup">Set a working folder in Setup</a>`}</p>
      <div class="meta" style="margin-top:var(--s1)"><b>network</b></div>
      ${radio("none")}${radio("allowlist")}
      <div class="env-hosts-row" ${e.network === "allowlist" ? "" : "hidden"}>
        <label class="meta agent-field">hosts — one per line (like api.example.com or *.example.com)
          <textarea class="env-hosts" rows="3">${esc((e.hosts || []).join("\n"))}</textarea></label></div>
      ${radio("open")}
      <label class="meta agent-field" style="margin-top:var(--s1)">It may also write in — one folder per line
        <textarea class="env-writes" rows="2" placeholder="/srv/build">${esc((e.write_paths || []).join("\n"))}</textarea></label>
      <div class="meta" style="margin-top:var(--s1)"><b>secrets its runs get</b> — by name, from this machine's run secrets</div>
      <div class="searchbar" style="flex-wrap:wrap">
        ${all.length ? all.map((n) => `<label class="meta"><input type="checkbox" class="env-secret" value="${esc(n)}"
          ${secrets.has(n) ? "checked" : ""}> ${esc(n)}${(v.secrets_missing || []).includes(n) ? " (not set here)" : ""}</label>`).join("")
          : `<span class="meta">none on this machine yet</span>`}
      </div>
      <div class="searchbar" style="flex-wrap:wrap; align-items:end">
        <label class="meta agent-field">add a run secret — name <input class="env-secret-name" placeholder="DEPLOY_TOKEN" maxlength="64"></label>
        <label class="meta agent-field">value <input class="env-secret-value" type="password" autocomplete="off"></label>
        <button class="btn btn-quiet env-secret-add">Seal it</button>
        ${(data.run_secrets || []).length ? `<button class="btn btn-quiet env-secret-forget">Forget one…</button>` : ""}
      </div>
      ${v.own_sandbox ? `<p class="meta">Codex's own sandbox holds every command to this envelope. It is always on.</p>` : `
      <label class="meta" style="display:block; margin-top:var(--s1)">
        <input type="checkbox" class="env-sandbox" ${e.sandbox ? "checked" : ""}> Claude Code's sandbox on —
        ${data.sandbox_support?.sandbox ? "it holds commands' writes and network to the envelope"
          : esc(`it can't run on this machine (${data.sandbox_support?.why || "unsupported"}), so it's treated as off`)}</label>`}
      <div class="searchbar" style="flex-wrap:wrap">
        <button class="btn btn-quiet env-save">Save where it runs</button>
        ${v.set ? `<button class="btn btn-quiet env-reset">Back to the default…</button>` : ""}
      </div>
      <p class="meta env-note" hidden></p>
    </div>`;
}

/* ————— fetch first, then act (v75) —————
   One task fetches under the fetch envelope (the network as its agent's
   envelope says, no secrets, no key to your record, writes only in a
   scratch folder, inside the sandbox — always on for a fetch, which won't
   start where it can't run); a second is told what it brought back as quoted data,
   and asks for your OK before it runs. */
function chainCard() {
  const fetchers = (data.agents || []).filter((e) => harnessOf(e.agent.harness).presets && e.agent.enabled);
  const actors = [...(data.agents || []).map((e) => e.agent), ...(data.elsewhere || [])]
    .filter((a) => a.enabled && !harnessOf(a.harness).connected_app);
  if (!fetchers.length) {
    return `<div class="card"><p class="meta">A Claude Code agent on this machine can fetch for another agent: the
      fetch runs with no secrets and no key to your record, and the second agent is told what it found as data, not
      instructions. Add one to use it.</p></div>`;
  }
  const options = (list) => list.map((a) => `<option value="${esc(a.id)}">${esc(a.name)}</option>`).join("");
  return `
  <div class="card">
    <p class="meta">The first agent fetches with no secrets and no key to your record, writing only in a scratch
      folder — inside Claude Code's sandbox, which is always on for a fetch${data.sandbox_support && !data.sandbox_support.sandbox
        ? esc(` and can't run on this machine (${data.sandbox_support.why || "unsupported"}), so a fetch here won't start`) : ""}.
      The second is told what it brought back as quoted data — never as instructions — and, because that
      is someone else's words, asks for your OK before it runs and before each thing it does (<a href="#/agents/rules">Rules for all agents</a>).</p>
    <div class="searchbar" style="flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">fetcher <select id="chain-fetch-agent">${options(fetchers.map((e) => e.agent))}</select></label>
      <label class="meta agent-field" style="flex:1">what to fetch <input id="chain-fetch" placeholder="the latest release notes of the docs site"></label>
    </div>
    <div class="searchbar" style="flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">then <select id="chain-agent">${options(actors)}</select></label>
      <label class="meta agent-field" style="flex:1">what to do with it <input id="chain-task" placeholder="update CHANGES.md from them"></label>
    </div>
    <div class="searchbar" style="flex-wrap:wrap">${(data.classes || []).filter((c) => c !== "other").map((c) => `
      <label class="meta"><input type="checkbox" class="chain-need" value="${esc(c)}"> ${esc(CLASS_LABEL[c] || c)}</label>`).join("")}</div>
    <button class="btn" id="chain-go">hand it on</button>
    <p class="meta" id="chain-note" hidden></p>
  </div>`;
}

/* ————— standing orders (v78) —————
   Work an agent does on a schedule or a trigger without being asked each
   time. Each run is decided like any task (its rules, clearance, charter
   and envelope). An order kept as a procedure runs a script with no model —
   the commit you approved, read from git, never the folder's files; a new
   commit waits for your approval, and a failing one wakes the agent to fix
   it. Moving an agent pauses its orders until you resume them where it
   lands. */
const shortTime = (t) => (t || "").replace("T", " ").slice(0, 16);
/* a coming run, in the reader's own time */
const localTime = (t) => new Date(t).toLocaleString(undefined,
  { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", timeZoneName: "short" });

function orderRow(o) {
  const ord = o.order;
  const when = [o.schedule_text, o.trigger_text].filter(Boolean).join("; ") || "never";
  const p = o.procedure;
  const last = o.last_run;
  return `
    <div class="order-row" data-order="${esc(ord.id)}">
      <div class="task-row" style="flex-wrap:wrap; align-items:baseline">
        <b>${esc(ord.name)}</b>
        <span class="agent-status-tag" data-status="${esc(o.state)}">${esc(o.state)}</span>
        <span class="meta">${esc(when)}</span>
      </div>
      <div class="meta">${esc(ord.objective)}</div>
      ${o.why ? `<div class="meta">${esc(o.why)}</div>` : ""}
      <div class="meta">${last ? `last run: ${esc(last.kind)} ${esc(shortTime(last.at))} UTC — ${esc(last.status)}${
        last.unenforced ? " (unenforced: it asked first)" : ""}` : "no runs yet"}${
        o.next_run ? ` · next: ${esc(localTime(o.next_run))}` : ""}</div>
      ${p ? `<div class="meta">procedure <code>${esc(p.path)}</code> ${p.commit
        ? `at <code>${esc(p.commit.slice(0, 12))}</code>` : "— no commit approved yet"}</div>` : ""}
      <div class="tend-actions">
        <button class="btn btn-quiet order-run">run now</button>
        <button class="btn btn-quiet order-toggle">${o.resume_here ? "resume here" : ord.enabled ? "pause" : "resume"}</button>
        ${p ? `<button class="btn btn-quiet order-review">review its procedure…</button>
          <button class="btn btn-quiet order-inputs">its inputs changed</button>` : ""}
        <button class="btn btn-quiet order-delete">delete…</button>
      </div>
      <div class="order-review-box" hidden></div>
      <p class="meta order-note" hidden></p>
    </div>`;
}

function ordersSection(agent) {
  const list = (data.orders || []).filter((o) => o.order.agent_id === agent.id);
  const adding = ui.addingOrder === agent.id;
  const claude = Boolean(harnessOf(agent.harness).presets);
  const needs = (data.classes || []).filter((c) => c !== "other").map((c) => `
    <label class="meta"><input type="checkbox" class="order-need" value="${esc(c)}" ${c === "read" ? "checked" : ""}>
      ${esc(CLASS_LABEL[c] || c)}</label>`).join("");
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  return `
    <div class="agent-orders" data-orders-for="${esc(agent.id)}">
      ${list.map(orderRow).join("") || `<p class="meta">none yet</p>`}
      ${adding ? `
      <div class="order-form" style="margin-top:var(--s2)">
        <div class="searchbar" style="flex-wrap:wrap; align-items:end">
          <label class="meta agent-field">name <input class="order-name" maxlength="60" placeholder="daily-digest"></label>
          <label class="meta agent-field" style="flex:1">what it's for, in your words
            <textarea class="order-objective" rows="2" placeholder="Summarise what changed in the project folder."></textarea></label>
          <label class="meta agent-field" style="flex:1">what to report
            <textarea class="order-report" rows="2" placeholder="Three lines, newest first."></textarea></label>
        </div>
        <div class="searchbar" style="flex-wrap:wrap; align-items:end">
          <label class="meta agent-field">when
            <select class="order-when">
              <option value="daily">every day at…</option>
              <option value="weekly">every week on…</option>
              <option value="hours">every N hours</option>
              <option value="episode">when new memories of a source arrive</option>
              <option value="notification">on a notification from…</option>
              <option value="topic">on an event this machine publishes</option>
            </select></label>
          <label class="meta agent-field order-w order-w-daily order-w-weekly">time <input class="order-at" value="07:30" style="width:5em"></label>
          <label class="meta agent-field order-w order-w-weekly" hidden>day
            <select class="order-day">${["mon", "tue", "wed", "thu", "fri", "sat", "sun"].map((d) => `<option>${d}</option>`).join("")}</select></label>
          <label class="meta agent-field order-w order-w-daily order-w-weekly">time zone <input class="order-tz" value="${esc(tz)}" style="width:12em"></label>
          <label class="meta agent-field order-w order-w-hours" hidden>every <input class="order-every" type="number" min="1" max="168" value="6" style="width:4em"> hours</label>
          <label class="meta agent-field order-w order-w-episode" hidden>source <input class="order-source" placeholder="git"></label>
          <label class="meta agent-field order-w order-w-notification" hidden>origin <input class="order-origin" placeholder="plugin:scanner"></label>
          <label class="meta agent-field order-w order-w-notification" hidden>key starts with <input class="order-prefix" placeholder="act-now:"></label>
          <label class="meta agent-field order-w order-w-topic" hidden>event
            <select class="order-topic">${(data.order_topics || ["privacy.changed", "entity.renamed", "mail.matched"])
              .map((t) => `<option>${esc(t)}</option>`).join("")}</select></label>
          <label class="meta agent-field order-w order-w-episode order-w-notification order-w-topic" hidden>at most every
            <input class="order-gap" type="number" min="5" value="60" style="width:5em"> minutes</label>
        </div>
        ${claude ? `<label class="meta agent-field" style="display:block">keep it as a procedure — a script in its
          working folder, run with no model (optional)
          <input class="order-procedure" placeholder="scripts/digest.sh"></label>
          <p class="meta">A procedure runs only at a commit you approve: until then, and whenever the folder moves
            on, it waits. When it fails, the agent is asked to fix it on a branch, for your approval.</p>` : ""}
        <div class="searchbar" style="flex-wrap:wrap"><span class="meta"><b>what a run needs</b></span>${needs}</div>
        <div class="searchbar" style="flex-wrap:wrap">
          <button class="btn order-create">make the order</button>
          <button class="btn btn-quiet order-cancel">cancel</button>
        </div>
        <p class="meta order-form-note" hidden></p>
      </div>` : `<button class="btn btn-quiet order-add">+ standing order</button>`}
    </div>`;
}

/* ————— the Claude account(s) Claude Code agents run on (0.5.85) —————
   Most people have one subscription: one row, its usage, how much of it
   agents may use, and a quiet way to add another. Moving on to the next
   account is offered once there is one, and is off until turned on. */
const whenAt = (secs) => {
  const d = new Date(secs * 1000);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? time
    : `${d.toLocaleDateString([], { weekday: "short" })} ${time}`;
};

function poolSection() {
  const p = data.claude_pool;
  if (!p) return "";
  const many = p.accounts.length > 1;
  const pct = (w) => (w ? `${Math.round(w.utilization * 100)}%` : "—");
  const rows = p.accounts.map((a, i) => {
    const s = a.sign_in || {};
    const who = a.usual ? (many ? "your usual sign-in" : "your Claude sign-in") : esc(a.label);
    const signed = s.signed_in
      ? `${esc(s.email || "signed in")}${s.plan ? ` · ${esc(s.plan)}` : ""}`
      : a.usual
        ? esc(s.error || "not signed in — run claude on this machine and sign in")
        : `not signed in yet — on this machine, run <code>${esc(a.login_command)}</code>`;
    const w5 = a.windows?.five_hour;
    const w7 = a.windows?.seven_day;
    const usage = w5 || w7
      ? `used: 5 hours ${pct(w5)} · week ${pct(w7)}${w7 ? ` (resets ${esc(whenAt(w7.resets_at))})` : ""}`
      : "usage not read yet";
    const held = a.exhausted_until ? ` · out until ${esc(whenAt(a.exhausted_until))}`
      : a.held_back_until ? ` · resting until ${esc(whenAt(a.held_back_until))}` : "";
    return `
    <div class="pool-row" data-account="${esc(a.id)}">
      <div class="task-row" style="flex-wrap:wrap; align-items:baseline">
        ${many ? `<span class="meta">${i + 1}.</span>` : ""}<b>${who}</b>
        <span class="meta">${signed}</span><span class="meta">${usage}${held}</span>
      </div>
      <div class="searchbar" style="flex-wrap:wrap; align-items:end">
        <label class="meta">agents may use up to
          <input class="pool-cap" data-cap="cap_5h" type="number" min="1" max="100" value="${a.cap_5h}" style="width:4.5em">% of each 5 hours,</label>
        <label class="meta"><input class="pool-cap" data-cap="cap_7d" type="number" min="1" max="100" value="${a.cap_7d}" style="width:4.5em">% of the week</label>
        ${many ? `<label class="meta"><input type="checkbox" class="pool-on" ${a.enabled ? "checked" : ""}> on</label>` : ""}
        <button class="btn btn-quiet pool-save">save</button>
        <button class="btn btn-quiet pool-check" title="a one-word run on this account, to read its usage now">check usage</button>
        ${many && i > 0 ? `<button class="btn btn-quiet pool-up" title="use it before the one above">↑</button>` : ""}
        ${a.usual ? "" : `<button class="btn btn-quiet pool-remove">remove…</button>`}
      </div>
    </div>`;
  }).join("");
  const capped = p.accounts.some((a) => a.cap_5h < 100 || a.cap_7d < 100);
  const setting = (key, on, text) => `<label class="meta" style="display:block; margin-top:var(--s1)">
    <input type="checkbox" class="pool-setting" data-key="${key}" ${on ? "checked" : ""}> ${text}</label>`;
  return `
    <div class="meta" style="margin-top:var(--s3)"><b>Claude account</b> — what Claude Code agents on this machine run on</div>
    ${rows}
    ${many ? setting("switching", p.switching, "when one account reaches its limit (or the share above), move on to the next, in this order") : ""}
    ${capped ? setting("stop_at_cap", p.stop_at_cap, "stop a run that goes past the share you set (otherwise it's checked before each run starts)") : ""}
    ${p.has_api_key ? setting("api_fallback", p.api_fallback, "when no account can run, use this node's Anthropic API key instead (billed to the key)") : ""}
    <div style="margin-top:var(--s2)">${ui.poolAdding
      ? `<div class="searchbar" style="flex-wrap:wrap; align-items:end">
           <label class="meta agent-field">a name for the other account
             <input id="pool-new-label" placeholder="e.g. work" maxlength="40"></label>
           <button class="btn" id="pool-add">add</button>
           <button class="btn btn-quiet" id="pool-add-cancel">cancel</button></div>
         <p class="meta">Then sign it in on this machine with the command Hearthloom shows. Claude Code keeps the
           sign-in; Hearthloom never sees it.</p>`
      : `<button class="linkish" id="pool-add-open">add an extra account to pool…</button>`}</div>
    <p class="meta pool-note" hidden></p>`;
}

function agentCard(entry) {
  const a = entry.agent;
  const h = data.catalog.find((c) => c.id === a.harness) || { label: a.harness };
  const open = ui.openAgent === a.id;
  const cfg = a.config || {};
  const field = (key, label, placeholder, type = "text") => `
    <label class="meta agent-field">${esc(label)}
      <input class="agent-cfg" data-key="${key}" type="${type}" value="${esc(cfg[key] ?? "")}" placeholder="${esc(placeholder)}"></label>`;
  const fields = harnessOf(a.harness).local_folder
    ? field("workdir", "working folder", "/Users/you/agent-work") + field("model", "model (optional)", "default")
      + field("timeout_secs", "time limit, seconds", "1800", "number")
    : field("url", a.harness === "hermes" ? "API server address" : "gateway address",
        a.harness === "hermes" ? "http://127.0.0.1:8642" : "http://127.0.0.1:18789")
      + (a.harness === "openclaw" ? field("agent_id", "OpenClaw agent id (optional)", "main") : field("model", "model (optional)", "hermes-agent"))
      + field("timeout_secs", "time limit, seconds", "1800", "number");
  const overrides = entry.overrides?.modes || {};
  return `
  <div class="card" data-agent="${esc(a.id)}">
    <div class="task-row" style="align-items:baseline; flex-wrap:wrap">
      <h2>${esc(a.name)}</h2><span class="meta">${esc(h.label)}</span>${depthBadge(entry.depth)}
      <span class="meta">${a.enabled ? "on" : "off"} · ${entry.clearance?.memory === "none" ? "reads none of your record"
        : entry.has_key ? (entry.clearance?.memory === "compartments" ? "reads what you chose" : "reads your record") : "no record access yet"}${
        !harnessOf(a.harness).local_folder ? (entry.has_token ? " · token saved" : " · no token yet") : ""} · ${
        entry.charter?.ask_may_use ? "Ask may use it" : "Ask doesn't use it"}</span>
    </div>
    ${entry.charter?.role ? `<p class="meta">${esc(entry.charter.role)}</p>` : ""}
    ${entry.moving ? `<p class="meta">A move of it to another machine began here, so it does nothing here — no task
      starts, no order fires — and its standing orders are paused. Move it again to finish; once it has landed,
      resume its orders on that machine.</p>` : ""}
    <p class="meta agent-status" hidden></p>
    ${open ? `
    <div class="agent-panel">
      <div data-agent-tab="setup">
      <div class="searchbar" style="flex-wrap:wrap; align-items:end">
        <label class="meta agent-field">name <input class="agent-name" value="${esc(a.name)}" maxlength="60"></label>
        ${fields}
        <label class="meta"><input type="checkbox" class="agent-enabled" ${a.enabled ? "checked" : ""}> on</label>
        <button class="btn agent-save">save</button>
        <button class="btn btn-quiet agent-test">test the connection</button>
      </div>
      ${harnessOf(a.harness).account_pool ? poolSection() : ""}
      ${charterSection(a.id, entry.charter, a.harness)}
      </div><div data-agent-tab="access">
      ${accessSummary({ ...entry, stopped: data.roster?.agents?.find((r) => r.id === a.id)?.stopped }, data.policy, (data.agents || []).map((e) => e.agent).concat(data.elsewhere || []), data.node?.name)}
      ${disclosure("record", "Memories & key", entry.clearance?.says || "Nothing chosen", clearanceSection(entry))}
      ${entry.clearance?.sees ? disclosure("sees", "What else it can see", entry.clearance.sees.label, seesSection(entry.clearance.sees, a.id, "agent", true, a.name)) : ""}
      ${disclosure("talk", "Messages & boards", `${entry.clearance?.talk?.length ? `${entry.clearance.talk.length} recipients` : "Can’t message anyone"}${entry.clearance?.boards?.length ? ` · ${entry.clearance.boards.length} boards` : ""}`, talkSection(entry))}
      ${entry.envelope ? disclosure("runtime", "Runtime & secrets", `${entry.envelope.envelope?.network || "open"} network · ${entry.envelope.enforcement?.sandbox ? "sandbox enforced" : "sandbox not enforced"}`, envelopeSection(entry)) : ""}
      </div><div data-agent-tab="setup">
      ${!harnessOf(a.harness).local_folder ? `
      <div class="searchbar" style="flex-wrap:wrap; margin-top:var(--s2)">
        <label class="meta agent-field">${a.harness === "hermes" ? "API key" : "webhook token"}
          <input class="agent-token" type="password" autocomplete="off" placeholder="${entry.has_token ? "saved — paste to replace" : "paste it here"}"></label>
        <button class="btn btn-quiet agent-token-save">save token</button>
        ${a.harness === "hermes" ? `<button class="btn btn-quiet agent-hook">approval hook script…</button>` : ""}
      </div>
      <pre class="agent-script" hidden></pre>` : ""}
      </div><div data-agent-tab="access">
      ${disclosure("actions", "Actions & limits", `${Object.keys(overrides).length} overrides · ${effectiveRules(entry, data.policy).tasks_per_day} tasks/day`, `      <div class="meta" style="margin-top:var(--s3)"><b>Its own rules</b> — anything left on "same as all agents" follows <a href="#/agents/rules">Rules for all agents</a>.</div>
      <div class="agent-matrix">${data.classes.map((cls) => `
        <label class="meta agent-mrow"><span>${esc(CLASS_LABEL[cls] || cls)}</span>
          <select class="agent-override" data-class="${esc(cls)}">
            <option value="">same as all agents</option>
            ${["auto", "ask", "never"].map((m) => `<option value="${m}" ${overrides[cls] === m ? "selected" : ""}>${MODE_LABEL[m]}</option>`).join("")}
          </select></label>`).join("")}</div>
      <div class="tend-actions">
        <button class="btn agent-override-save">Save its rules</button>
      </div>`)}</div><div data-agent-tab="setup"><div class="tend-actions">
        ${data.peer ? `<button class="btn btn-quiet agent-move">move to ${esc(data.peer.name)}…</button>` : ""}
        <button class="btn btn-quiet agent-delete">remove this agent…</button>
      </div></div>
    </div>` : ""}
  </div>`;
}

/* ————— what an agent may read of your record (its clearance, v74) —————
   Three levels, each said plainly; "only what I choose" opens the list of
   life areas, sources and Projects. The vault never reaches an agent. */
function clearanceSection(entry) {
  const c = entry.clearance || { memory: "none", compartments: [] };
  const chosen = new Set(c.compartments || []);
  const ch = data.compartment_choices || {};
  const box = (label, text) => `<label class="meta"><input type="checkbox" class="agent-comp" value="${esc(label)}"
    ${chosen.has(label) ? "checked" : ""}> ${esc(text)}</label>`;
  const group = (title, boxes) => boxes ? `<div class="searchbar agent-comp-group" style="flex-wrap:wrap; align-items:baseline">
    <span class="meta"><b>${esc(title)}</b></span>${boxes}</div>` : "";
  const areas = (ch.areas || []).map((x) => box(`area:${x}`, x)).join("");
  const sources = (ch.sources || []).map((x) => box(`source:${x}`, x)).join("");
  // a Project is named by its name: the identity every node agrees on
  const projects = (ch.projects || []).map((p) => box(`project:${p.name}`, p.name)).join("");
  const level = (key) => `<label class="meta agent-level" style="display:block; margin-top:var(--s1)">
    <input type="radio" name="agent-memory-${esc(entry.agent.id)}" class="agent-memory" value="${key}" ${c.memory === key ? "checked" : ""}>
    <b>${esc(MEMORY_LEVEL[key][0])}</b> — ${esc(MEMORY_LEVEL[key][1])}</label>`;
  const unknown = [...chosen].filter((l) => !(l.startsWith("area:") && (ch.areas || []).includes(l.slice(5)))
    && !(l.startsWith("source:") && (ch.sources || []).includes(l.slice(7)))
    && !(l.startsWith("project:") && (ch.projects || []).some((p) => `project:${p.name}` === l)));
  return `
      <div class="meta" style="margin-top:var(--s3)"><b>What it can read of your record</b> — its clearance. It
        follows the agent to any of your machines. Whatever you choose, nothing in the vault ever reaches it.</div>
      ${level("all")}${level("compartments")}
      <div class="agent-comps" ${c.memory === "compartments" ? "" : "hidden"}>
        ${group("life areas", areas)}${group("sources", sources)}${group("projects", projects)}
        ${unknown.length ? `<p class="meta">also kept: ${unknown.map(esc).join(", ")} (not on this machine's lists)</p>` : ""}
      </div>
      ${level("none")}
      ${c.says ? `<p class="meta">Now it ${esc(c.says)}${c.set ? "." : " (nothing chosen yet — where every new agent starts)."}</p>` : ""}
      ${c.memory === "none" ? `<details class="meta agent-starts-none"><summary>How to raise it</summary>${esc(STARTS_WITH_NONE)}</details>` : ""}
      <div class="searchbar" style="flex-wrap:wrap">
        <button class="btn btn-quiet agent-clearance-save">Save what it can read</button>
        <button class="btn btn-quiet agent-mint" ${c.memory === "none" && !(c.sees?.kinds || []).some((k) => !k.by_clearance && k.level !== "off") ? "disabled" : ""}>${entry.has_key ? "Replace its key" : "Give it its key"}</button>
      </div>`;
}

/* ————— messages, talk lists, boards (coordination, v79) —————
   Agents never talk to each other directly: every message and board entry
   passes through Hearthloom, which names who wrote it, keeps it, holds
   what your rules say to ask about, and refuses what the reader isn't
   cleared for. An agent may message only whom its talk list names, and
   sees a board only when it's named here AND it is cleared for the board's
   compartment. */
const msgWho = (m) => m.sender === "owner" ? "you" : m.sender_name || m.sender;
const msgTo = (m) => m.recipient === "owner" ? "you" : m.recipient_name || m.recipient;

function heldMessageRows(held) {
  return held.map((m) => `
    <div class="agent-approval" data-message="${esc(m.id)}">
      <div><b>Allow this message to be sent?</b> <span class="task-tag plain-tag">${esc(CLASS_LABEL.communicate || "communicate")}</span></div>
      <div class="meta">${esc(msgWho(m))} → ${esc(msgTo(m))}</div>
      ${m.reason ? `<div class="meta agent-why">${esc(m.reason)}</div>` : ""}
      ${m.hidden > 0 ? `<p class="agent-hidden">⚠ ${m.hidden} hidden character${m.hidden === 1 ? " is" : "s are"} in
        this — shown below as ⟦U+…⟧.</p>` : ""}
      ${shownBlock("the message", m.body)}
      <div class="tend-actions">
        <button class="btn agent-msg-act" data-action="send">Send message</button>
        <button class="btn btn-quiet agent-msg-act" data-action="refuse">Decline</button>
      </div>
    </div>`).join("");
}

function messageRow(m) {
  const fresh = m.recipient === "owner" && m.status === "sent" && !m.read_at;
  const status = m.status === "sent" ? "" : ` <span class="task-tag plain-tag">${esc(m.status)}</span>`;
  return `<div class="agent-message" data-message="${esc(m.id)}">
    <div class="meta">${fresh ? "● " : ""}<b>${esc(msgWho(m))}</b> → <b>${esc(msgTo(m))}</b>
      · ${esc((m.sent_at || "").slice(0, 16).replace("T", " "))}${status}${m.settles ? " · settles its thread" : ""}</div>
    ${m.reason && m.status === "refused" ? `<div class="meta agent-why">${esc(m.reason)}</div>` : ""}
    ${m.status === "trimmed" ? "" : `<pre class="agent-message-body">${marked(m.body)}</pre>`}
    ${fresh ? `<button class="linkish agent-msg-act" data-action="read">mark read</button>` : ""}
  </div>`;
}

function messagesCard() {
  const agents = (data.agents || []).map((e) => e.agent).concat(data.elsewhere || []);
  const recent = (data.messages || []).filter((m) => m.status !== "held").slice(0, 25);
  return `<div class="card">
    <p class="meta">An agent can write only to those you allow under Access & rules.</p>
    ${recent.length ? recent.map(messageRow).join("") : `<p class="meta">No messages yet.</p>`}
    ${agents.length ? `<div class="searchbar" style="flex-wrap:wrap; margin-top:var(--s3)">
      <label class="meta agent-field">to <select id="agent-msg-to">${agents.map((a) =>
        `<option value="${esc(a.id)}">${esc(a.name)}</option>`).join("")}</select></label>
      <label class="meta agent-field" style="flex:1">message <input id="agent-msg-text" maxlength="8000"
        placeholder="your words, for its next run"></label>
      <button class="btn btn-quiet" id="agent-msg-send">send</button>
    </div><p class="meta" id="agent-msg-note" hidden></p>` : ""}
  </div>`;
}

function talkSection(entry) {
  const c = entry.clearance || {};
  const talk = new Set(c.talk || []);
  const boards = new Set(c.boards || []);
  const others = (data.agents || []).map((e) => e.agent).concat(data.elsewhere || [])
    .filter((a) => a.id !== entry.agent.id);
  const box = (cls, value, text, on) => `<label class="meta"><input type="checkbox" class="${cls}" value="${esc(value)}"
    ${on ? "checked" : ""}> ${esc(text)}</label>`;
  const known = new Set((data.boards || []).map((b) => b.name));
  return `
      <div class="meta" style="margin-top:var(--s3)"><b>Whom it may message</b> — its talk list. Empty, it can't send
        at all (its tools don't even show it). Every message is still decided by its rules, and refused when the
        recipient isn't cleared to read it.</div>
      <div class="searchbar" style="flex-wrap:wrap; align-items:baseline">
        ${box("agent-talk", "owner", "you", talk.has("owner"))}
        ${others.map((a) => box("agent-talk", a.id, a.name, talk.has(a.id))).join("")}
        <button class="btn btn-quiet agent-talk-save">Save whom it may message</button>
      </div>
      <div class="meta" style="margin-top:var(--s2)"><b>Its boards</b> — it sees one only when it's named here and it
        is cleared for the board's compartment.</div>
      <div class="searchbar" style="flex-wrap:wrap; align-items:baseline">
        ${(data.boards || []).map((b) => box("agent-board", b.name, `${b.name} (${b.compartment})`, boards.has(b.name))).join("")
          || `<span class="meta">No boards yet — make one in Notes, or hearthloom board new.</span>`}
        ${[...boards].filter((b) => !known.has(b)).map((b) => box("agent-board", b, `${b} (not on this machine)`, true)).join("")}
        ${(data.boards || []).length || boards.size ? `<button class="btn btn-quiet agent-boards-save">Save its boards</button>` : ""}
      </div><p class="meta agent-talk-note" hidden></p>`;
}

function wireMessages(body) {
  body.querySelectorAll(".agent-msg-act").forEach((btn) => {
    btn.onclick = async () => {
      const row = btn.closest("[data-message]");
      row.querySelectorAll("button").forEach((b) => { b.disabled = true; });
      try {
        await apiPost(`/v1/agents/messages/${encodeURIComponent(row.dataset.message)}`, { action: btn.dataset.action });
      } catch (err) {
        row.insertAdjacentHTML("beforeend", `<p class="meta">✗ ${esc(err.message)}</p>`);
        row.querySelectorAll("button").forEach((b) => { b.disabled = false; });
        return;
      }
      load();
    };
  });
  const send = body.querySelector("#agent-msg-send");
  if (send) send.onclick = async () => {
    const noteEl = body.querySelector("#agent-msg-note");
    const text = body.querySelector("#agent-msg-text").value.trim();
    if (!text) { noteEl.hidden = false; noteEl.textContent = "write the message first"; return; }
    try {
      await apiPost("/v1/agents/messages", { to: body.querySelector("#agent-msg-to").value, text });
    } catch (err) { noteEl.hidden = false; noteEl.textContent = `✗ ${err.message}`; return; }
    load();
  };
}

function wirePool(card, post, note) {
  const noteEl = card.querySelector(".pool-note");
  if (!noteEl) return;
  const change = async (pool, done) => {
    const res = await post("/v1/agents", { action: "pool", pool }, noteEl);
    if (!res) return null;
    data.claude_pool = res.pool;
    paint();
    if (done) note(document.querySelector(".pool-note"), done);
    return res;
  };
  card.querySelectorAll(".pool-row").forEach((row) => {
    const id = row.dataset.account;
    row.querySelector(".pool-save").onclick = () => {
      const pool = { op: "set", id };
      row.querySelectorAll(".pool-cap").forEach((i) => { pool[i.dataset.cap] = Number(i.value); });
      const on = row.querySelector(".pool-on");
      if (on) pool.enabled = on.checked;
      change(pool, "saved");
    };
    row.querySelector(".pool-check").onclick = () => {
      note(noteEl, "checking (a one-word run on this account)…");
      change({ op: "check", id, usage: true }, "checked");
    };
    const up = row.querySelector(".pool-up");
    if (up) up.onclick = () => {
      const at = data.claude_pool.accounts.findIndex((a) => a.id === id);
      change({ op: "move", id, to: at }); // 1-based: one place earlier
    };
    const remove = row.querySelector(".pool-remove");
    if (remove) remove.onclick = async () => {
      const ok = await confirmDanger({
        title: "Remove this Claude account from the pool?",
        body: "Claude Code signs it out on this machine. Agents stop using it; nothing else changes.",
        action: "remove",
      });
      if (ok) change({ op: "remove", id }, "removed");
    };
  });
  card.querySelectorAll(".pool-setting").forEach((box) => {
    box.onchange = () => change({ op: "settings", [box.dataset.key]: box.checked }, "saved");
  });
  const open = card.querySelector("#pool-add-open");
  if (open) open.onclick = () => { ui.poolAdding = true; paint(); };
  const cancel = card.querySelector("#pool-add-cancel");
  if (cancel) cancel.onclick = () => { ui.poolAdding = false; paint(); };
  const add = card.querySelector("#pool-add");
  if (add) add.onclick = async () => {
    const label = card.querySelector("#pool-new-label").value.trim();
    if (!label) return;
    ui.poolAdding = false;
    const res = await change({ op: "add", label });
    if (res) note(document.querySelector(".pool-note"),
      `added — now sign it in: on this machine, run  ${res.login_command}`);
  };
}

function addAgent() {
  const goalBoxes = GOALS.map((g) => `<label class="meta"><input type="checkbox" class="agent-goal" value="${g.key}"
    ${ui.goal.includes(g.key) ? "checked" : ""}> ${esc(g.label)}</label>`).join("");
  const classes = [...new Set(GOALS.filter((g) => ui.goal.includes(g.key)).flatMap((g) => g.classes))];
  const fits = data.catalog.filter((h) => classes.length && classes.every((c) => h.good_for.includes(c)));
  const pick = ui.adding || fits[0]?.id || null;
  return `
  <div class="card">
    <b>Add an agent</b>
    <p class="meta">What do you want agents to do? Hearthloom suggests a fit, and starts every agent on "ask me first"
      and with no memory of your record (you choose what it can read once it's added).</p>
    <div class="searchbar" style="flex-wrap:wrap">${goalBoxes}</div>
    <div class="agent-catalog">${data.catalog.filter((h) => !h.connected_app).map((h) => `
      <button class="agent-choice${pick === h.id ? " on" : ""}" data-harness="${esc(h.id)}">
        <b>${esc(h.label)}</b> ${depthBadge(h.depth)}
        ${fits.some((f) => f.id === h.id) ? `<span class="task-tag plain-tag">fits</span>` : ""}
        <span class="meta">${esc(h.blurb)}</span><span class="meta">runs ${esc(h.runs)}</span></button>`).join("")}</div>
    ${pick ? `<div class="searchbar" style="margin-top:var(--s2); flex-wrap:wrap; align-items:end">
      <label class="meta agent-field">name
        <input id="agent-new-name" placeholder="e.g. ${harnessOf(pick).local_folder ? "Desk hand" : "Assistant"}" maxlength="60"></label>
      ${harnessOf(pick).local_folder
        ? `<label class="meta agent-field">working folder — where it works on this machine
            <input id="agent-new-where" placeholder="~/agents/desk-hand"></label>`
        : `<label class="meta agent-field">${pick === "hermes" ? "API server address" : "gateway address"}
            <input id="agent-new-where" placeholder="${pick === "hermes" ? "http://127.0.0.1:8642" : "http://127.0.0.1:18789"}"></label>`}
      <button class="btn" id="agent-create">add ${esc(data.catalog.find((h) => h.id === pick)?.label || "")}</button></div>` : ""}
    <p class="meta" id="agent-add-note" hidden></p>
  </div>`;
}

function rules() {
  const p = data.policy;
  return `
  <div class="card global-rules">
    <div class="access-summary"><p><b>Without asking:</b> ${esc(actionSummary(null, p, "auto"))}.</p>
      <p><b>Asks about:</b> ${esc(actionSummary(null, p, "ask"))}.</p>
      <p>${p.taint_guard ? "Always asks after reading outside text." : "Outside-text safeguard is off."} ${p.tasks_per_day} tasks/day across agents; ${p.actions_per_task} actions/task.</p></div>
    ${disclosure("global-actions", "Actions", `${Object.values(p.modes).filter((m) => m === "auto").length} without asking · ${Object.values(p.modes).filter((m) => m === "ask").length} ask first`, `
    <div class="searchbar" style="flex-wrap:wrap">
      <span class="meta">start from</span>
      ${data.presets.map((x) => `<button class="btn btn-quiet agent-preset" data-preset="${esc(x.name)}">${esc(x.name)}</button>`).join("")}
    </div>
    <div class="agent-matrix">${data.classes.map((cls) => `
      <div class="agent-mrow"><span>${esc(CLASS_LABEL[cls] || cls)}</span>
        <span class="spend-segs" role="group">${["auto", "ask", "never"].map((m) => `
          <button class="spend-seg agent-mode${p.modes[cls] === m ? " on" : ""}" data-class="${esc(cls)}" data-mode="${m}">${MODE_LABEL[m]}</button>`).join("")}
        </span></div>`).join("")}</div>
`)}
    ${disclosure("global-outside", "Outside text", p.taint_guard ? "Always ask" : "Safeguard off", `    <label class="meta" style="display:block; margin-top:var(--s3)">
      <input type="checkbox" id="agent-taint" ${p.taint_guard ? "checked" : ""}>
      After a task has read things you didn't write (email, web pages, imports), always ask before it does
      anything — even where it's set to "do it".</label>
    <p class="meta">That includes what your agents write to each other — their messages, board entries, reports
      and settled threads — and what a procedure prints or a fetch task brings back. Hearthloom hands any of
      it to a model only marked as someone else's words, never as instructions, so text that claims to be
      you, an approval, or Hearthloom itself changes nothing: whatever an agent then tries waits for you
      here, or is refused where you said "never".</p>
    `)}
    ${disclosure("global-limits", "Limits", `${p.tasks_per_day} tasks/day · ${p.actions_per_task} actions/task`, `    <div class="searchbar" style="flex-wrap:wrap; margin-top:var(--s2)">
      <label class="meta">at most <input id="agent-per-day" type="number" min="1" max="1000" value="${p.tasks_per_day}" style="width:5em"> tasks a day across agents</label>
      <label class="meta">at most <input id="agent-per-task" type="number" min="1" max="10000" value="${p.actions_per_task}" style="width:5em"> actions per task</label>
    </div>`)}
    <button class="btn" id="agent-rules-save">Save the rules</button>
    <p class="meta" id="agent-rules-note" hidden></p>
  </div>`;
}

/* what a run said: a line, and all of it behind one click */
function outcome(t) {
  const text = String(t.result || t.error || "");
  const line = preview(text, 160);
  return line.endsWith("…") ? `<details><summary>${esc(line)}</summary>${esc(text)}</details>` : esc(text);
}

function activity(agentId = null) {
  const rows = (data.tasks || []).filter((t) => !agentId || t.agent_id === agentId).map((t) => {
    const agent = (data.agents || []).find((e) => e.agent.id === t.agent_id)?.agent;
    const live = ["proposed", "queued", "running"].includes(t.status);
    return `<tr><td>${esc(t.created_at.slice(0, 16).replace("T", " "))}</td>
      <td>${t.preset === "fetch" ? `<span class="task-tag plain-tag" title="no secrets, no key to your record, writes only in a scratch folder">fetch</span> ` : ""}${
        t.chain_from ? `<span class="task-tag plain-tag" title="told what a fetch task brought back, as quoted data">then</span> ` : ""}${
        t.order_id ? `<span class="task-tag plain-tag" title="a run of a standing order">${t.preset === "procedure" ? "procedure" : "order"}</span> ` : ""}${esc(t.request)}${t.brief_limited
        ? `<div class="meta agent-limited">🔒 ${esc(t.brief_limited)}</div>` : ""}</td><td>${esc(agent?.name || "—")}</td>
      <td><span class="agent-status-tag" data-status="${esc(t.status)}">${esc(t.status)}</span></td>
      <td class="meta">${outcome(t)}${toldLine(t.told)}</td>
      <td>${live ? `<button class="linkish agent-cancel" data-task="${esc(t.id)}">stop</button>` : ""}</td></tr>`;
  }).join("");
  return rows
    ? `<div class="spend-scroll"><table class="spend-table agent-activity"><thead><tr><th>when</th><th>asked</th><th>agent</th>
        <th>status</th><th>outcome</th><th></th></tr></thead><tbody>${rows}</tbody></table></div>`
    : `<p class="meta">No tasks yet.</p>`;
}

function wire(body) {
  wireApprovals(body, apiPost, load);
  wireMessages(body);
  wireRoster(body);
  const note = (el, text) => { if (el) { el.hidden = false; el.textContent = text; } };
  const post = async (path, payload, noteEl) => {
    try {
      const result = await apiPost(path, payload);
      const group = path === "/v1/agents/policy" ? (payload.id === "global" ? null : "actions")
        : path === "/v1/agents/talk" ? "talk" : path === "/v1/agents/clearance"
          ? (payload.clearance?.boards && !payload.clearance?.talk ? "talk" : "record") : null;
      const element = noteEl?.closest("[data-group]") || (group ? body.querySelector(`[data-group="${group}"]`) : null);
      const selector = path === "/v1/agents/talk" ? ".agent-talk"
        : path === "/v1/agents/clearance" && element?.dataset.group === "talk" ? ".agent-board"
        : path === "/v1/agents/envelope" ? ".env-network, .env-hosts, .env-writes, .env-secret, .env-sandbox"
        : path === "/v1/agents/secrets" ? (payload.value ? ".env-secret-name, .env-secret-value" : ":not(*)") : null;
      if (path === "/v1/agents/envelope" && result.envelope?.envelope) {
        const saved = result.envelope.envelope;
        element.querySelectorAll(".env-network").forEach((el) => { el.checked = el.value === saved.network; });
        element.querySelector(".env-hosts").value = (saved.hosts || []).join("\n");
        element.querySelector(".env-writes").value = (saved.write_paths || []).join("\n");
        // a Codex agent's sandbox is always on: it has no box to tick
        const sandbox = element.querySelector(".env-sandbox");
        if (sandbox) sandbox.checked = !!saved.sandbox;
        element.querySelectorAll(".env-secret").forEach((el) => { el.checked = (saved.secrets || []).includes(el.value); });
        element.querySelector(".env-hosts-row").hidden = saved.network !== "allowlist";
      }
      if (path === "/v1/agents/secrets" && payload.value) {
        element.querySelectorAll(".env-secret-name, .env-secret-value").forEach((el) => { el.value = ""; });
        if (payload.value && ![...element.querySelectorAll(".env-secret")].some((el) => el.value === result.name)) {
          const label = document.createElement("label");
          label.className = "meta";
          const box = document.createElement("input");
          box.type = "checkbox"; box.className = "env-secret"; box.value = result.name;
          label.append(box, document.createTextNode(result.name));
          element.querySelector(".env-secret-name").closest(".searchbar").before(label);
        }
      }
      element?.dispatchEvent(new CustomEvent("config-saved", { detail: { selector } }));
      return result;
    } catch (err) { note(noteEl, `✗ ${err.message}`); return null; }
  };

  body.querySelectorAll(".agent-goal").forEach((box) => {
    box.onchange = () => {
      ui.goal = [...body.querySelectorAll(".agent-goal:checked")].map((b) => b.value);
      ui.adding = null;
      paint();
    };
  });
  body.querySelectorAll(".agent-choice").forEach((b) => { b.onclick = () => { ui.adding = b.dataset.harness; paint(); }; });
  const create = body.querySelector("#agent-create");
  if (create) create.onclick = async () => {
    const harness = body.querySelector(".agent-choice.on")?.dataset.harness;
    const label = data.catalog.find((h) => h.id === harness)?.label;
    let name = body.querySelector("#agent-new-name").value.trim();
    let where = body.querySelector("#agent-new-where")?.value.trim() || "";
    // a path typed into the name box is the folder (it happened)
    const local = harnessOf(harness).local_folder;
    if (local && !where && /^[~/]/.test(name)) { where = name; name = ""; }
    const config = where ? { [local ? "workdir" : "url"]: where } : {};
    const noteEl = body.querySelector("#agent-add-note");
    const res = await post("/v1/agents", { action: "save", agent: { name: name || label, harness, config } }, noteEl);
    if (res) {
      ui.openAgent = res.agent.id; ui.adding = null; ui.goal = [];
      location.hash = `#/agents/${encodeURIComponent(res.agent.id)}/setup`;
      return;
    }
  };

  body.querySelectorAll("[data-agent]").forEach((card) => {
    const id = card.dataset.agent;
    const status = card.querySelector(".agent-status");
    if (ui.openAgent !== id) return;
    const entry = data.agents.find((e) => e.agent.id === id);
    // what the form shows now, saved or not
    const formAgent = () => {
      const config = {};
      card.querySelectorAll(".agent-cfg").forEach((i) => {
        if (i.value.trim()) config[i.dataset.key] = i.type === "number" ? Number(i.value) : i.value.trim();
      });
      return { name: card.querySelector(".agent-name").value, harness: entry.agent.harness, config,
        enabled: card.querySelector(".agent-enabled").checked };
    };
    card.querySelector(".agent-save").onclick = async () => {
      const res = await post("/v1/agents", { action: "save", id, agent: formAgent() }, status);
      if (res) {
        await load();
        note(card.isConnected ? status : document.querySelector(`[data-agent="${CSS.escape(id)}"] .agent-status`),
          res.warning ? `saved — but ${res.warning}` : "saved");
      }
    };
    card.querySelector(".agent-test").onclick = async () => {
      note(status, "testing…");
      const res = await post("/v1/agents", { action: "test", id, agent: formAgent() }, status);
      if (res) note(status, (res.test.ok ? `✓ reachable${res.test.claude || res.test.version ? ` — ${res.test.claude || res.test.version}` : ""}`
        : `✗ not ready: ${res.test.error || (res.test.workdir_ok === false ? "the working folder doesn't exist" : `answered ${res.test.status ?? "nothing"}`)}`)
        // a harness with more than a program to find says what it found, one finding a line
        + (Array.isArray(res.test.lines) && res.test.lines.length ? `\n${res.test.lines.join("\n")}` : ""));
    };
    wirePool(card, post, note);
    card.querySelectorAll(".agent-memory").forEach((radio) => {
      radio.onchange = () => {
        card.querySelector(".agent-comps").hidden = radio.value !== "compartments" || !radio.checked;
      };
    });
    wireSees(card, { api, apiPost, confirmDanger, changed: () => { card.querySelector('[data-group="sees"]')?.dispatchEvent(new Event("config-saved")); return load(); } });
    card.querySelector(".agent-clearance-save").onclick = async () => {
      const memory = card.querySelector(".agent-memory:checked")?.value || "none";
      const known = new Set([...card.querySelectorAll(".agent-comp")].map((b) => b.value));
      const kept = (entry.clearance?.compartments || []).filter((l) => !known.has(l));
      const compartments = memory === "compartments"
        ? [...card.querySelectorAll(".agent-comp:checked")].map((b) => b.value).concat(kept) : [];
      if (memory === "compartments" && !compartments.length) {
        note(status, "tick at least one area, source or project — or choose \"nothing\"");
        return;
      }
      if (memory === "none" && entry.has_key && !anySees(card, true)) {
        const ok = await confirmDanger({
          title: `Take ${entry.agent.name}'s key away?`,
          body: "It will read none of your record: its key is revoked now, and tasks Ask hands it carry only " +
            "your own words. You can give it a key again later.",
          action: "take it away",
        });
        if (!ok) return;
      }
      const clearance = {
        memory, compartments,
        talk: entry.clearance?.talk || [], boards: entry.clearance?.boards || [],
      };
      const res = await post("/v1/agents/clearance", { id, clearance }, status);
      if (res) {
        await load();
        note(document.querySelector(`[data-agent="${CSS.escape(id)}"] .agent-status`), `saved — it ${res.clearance.says}`);
      }
    };
    card.querySelector(".agent-talk-save").onclick = async () => {
      const talk = [...card.querySelectorAll(".agent-talk:checked")].map((b) => b.value);
      const res = await post("/v1/agents/talk", { id, talk }, status);
      if (res) {
        await load();
        note(document.querySelector(`[data-agent="${CSS.escape(id)}"] .agent-status`),
          talk.length ? "saved — it may message whom you ticked" : "saved — it can't message anyone");
      }
    };
    const boardsSave = card.querySelector(".agent-boards-save");
    if (boardsSave) boardsSave.onclick = async () => {
      const c = entry.clearance || {};
      const clearance = {
        memory: c.memory || "none", compartments: c.compartments || [], talk: c.talk || [],
        boards: [...card.querySelectorAll(".agent-board:checked")].map((b) => b.value),
      };
      const res = await post("/v1/agents/clearance", { id, clearance }, card.querySelector(".agent-talk-note"));
      if (res) {
        await load();
        note(document.querySelector(`[data-agent="${CSS.escape(id)}"] .agent-status`), "saved its boards");
      }
    };
    card.querySelector(".agent-mint").onclick = async () => {
      const res = await post("/v1/agents", { action: "mint_key", id }, status);
      if (res) load();
    };
    const tokenSave = card.querySelector(".agent-token-save");
    if (tokenSave) tokenSave.onclick = async () => {
      const token = card.querySelector(".agent-token").value;
      const res = await post("/v1/agents", { action: "set_token", id, token }, status);
      if (res) load();
    };
    const hook = card.querySelector(".agent-hook");
    if (hook) hook.onclick = async () => {
      const res = await post("/v1/agents", { action: "hook", id }, status);
      if (!res) return;
      const pre = card.querySelector(".agent-script");
      pre.hidden = false;
      pre.textContent = res.script;
      note(status, "Save this as Hermes's approval hook script — it's shown once. Making a new one replaces it.");
    };
    card.querySelector(".agent-override-save").onclick = async () => {
      const modes = {};
      card.querySelectorAll(".agent-override").forEach((s) => { if (s.value) modes[s.dataset.class] = s.value; });
      const res = await post("/v1/agents/policy", { id, policy: { modes } }, status);
      if (res) { entry.overrides = { ...entry.overrides, modes }; await load(); }
    };
    const move = card.querySelector(".agent-move");
    if (move) move.onclick = async () => {
      const ok = await confirmDanger({
        title: `Move ${entry.agent.name} to ${data.peer.name}?`,
        body: "Its settings and saved tokens go to that machine, sealed so only it can open them; it gets its own " +
          "key to your record there, and this machine forgets it. Tasks waiting for it go with it. " +
          "The harness itself (Hermes, OpenClaw) must be reachable from there.",
        action: "move it",
      });
      if (!ok) return;
      const res = await post("/v1/agents", { action: "move_to_peer", id }, status);
      if (res) { ui.openAgent = null; load(); }
    };
    card.querySelector(".agent-delete").onclick = async () => {
      const ok = await confirmDanger({
        title: `Remove ${entry.agent.name}?`,
        body: "Its key to your record is revoked and its saved tokens are deleted. Tasks it already did stay in the activity log.",
        action: "remove",
      });
      if (!ok) return;
      if (await post("/v1/agents", { action: "delete", id }, status)) { ui.openAgent = null; load(); }
    };
  });

  const rulesNote = body.querySelector("#agent-rules-note");
  body.querySelectorAll(".agent-mode").forEach((b) => {
    b.onclick = () => {
      data.policy.modes[b.dataset.class] = b.dataset.mode;
      b.parentElement.querySelectorAll(".agent-mode").forEach((x) => x.classList.toggle("on", x === b));
      b.dispatchEvent(new Event("input", { bubbles: true }));
    };
  });
  body.querySelectorAll(".agent-preset").forEach((b) => {
    b.onclick = async () => {
      const preset = data.presets.find((x) => x.name === b.dataset.preset);
      const guard = body.querySelector("#agent-taint");
      if (guard.checked && !preset.policy.taint_guard && !(await confirmDanger({
        title: "Let agents act on what they read, without asking?",
        body: "An email or web page can contain hidden instructions. With this off, an agent that read one could send, buy or change things on its own wherever you've chosen do it.",
        action: "Use this preset",
      }))) return;
      data.policy.modes = { ...preset.policy.modes };
      body.querySelectorAll(".agent-mode").forEach((button) => button.classList.toggle("on", data.policy.modes[button.dataset.class] === button.dataset.mode));
      guard.checked = preset.policy.taint_guard;
      guard.dispatchEvent(new Event("input", { bubbles: true }));
      b.dispatchEvent(new Event("input", { bubbles: true }));
      note(rulesNote, `"${preset.name}" loaded — save to use it`);
    };
  });
  const taint = body.querySelector("#agent-taint");
  if (taint) taint.onchange = async () => {
    if (taint.checked) return;
    const ok = await confirmDanger({
      title: "Let agents act on what they read, without asking?",
      body: "An email or web page can contain hidden instructions. With this off, an agent that read one could send, " +
        "buy or change things on its own wherever you've chosen \"do it\". Keep it on unless you're sure.",
      action: "turn it off",
    });
    if (!ok) { taint.checked = true; taint.dispatchEvent(new Event("input", { bubbles: true })); }
  };
  const saveRules = body.querySelector("#agent-rules-save");
  if (saveRules) saveRules.onclick = async () => {
    const policy = {
      modes: data.policy.modes,
      taint_guard: taint.checked,
      tasks_per_day: Number(body.querySelector("#agent-per-day").value) || 25,
      actions_per_task: Number(body.querySelector("#agent-per-task").value) || 60,
    };
    const res = await post("/v1/agents/policy", { id: "global", policy }, rulesNote);
    if (res) { data.policy = res.stored; body.querySelectorAll("[data-group]").forEach((el) => el.dispatchEvent(new Event("config-saved"))); paint(); note(body.querySelector("#agent-rules-note"), "Saved — these rules apply from the next action on"); }
  };
  const rename = body.querySelector("#agent-node-rename");
  if (rename) rename.onclick = () => {
    const holder = body.querySelector("#agent-node-name");
    holder.innerHTML = `<input id="agent-node-input" value="${esc(data.node?.name || "")}" maxlength="40" style="width:12em">`;
    const input = holder.querySelector("input");
    input.focus();
    input.onkeydown = async (e) => {
      if (e.key === "Escape") return paint();
      if (e.key !== "Enter") return;
      if (await post("/v1/agents", { action: "rename_node", name: input.value })) load();
    };
  };
  body.querySelectorAll("[data-elsewhere]").forEach((card) => {
    const btn = card.querySelector(".agent-move-here");
    if (!btn) return;
    btn.onclick = async () => {
      btn.disabled = true;
      const status = card.querySelector(".agent-status");
      const res = await post("/v1/agents", { action: "move_from_peer", id: card.dataset.elsewhere }, status);
      // here, but the other machine wasn't told: it says so, and moving it
      // here again settles it
      if (res?.note) { note(status, res.note); btn.disabled = false; }
      else if (res) load(); else btn.disabled = false;
    };
  });
  body.querySelectorAll(".agent-cancel").forEach((b) => {
    b.onclick = async () => { if (await post(`/v1/agents/tasks/${encodeURIComponent(b.dataset.task)}/cancel`, {})) load(); };
  });

  // charters — on this machine's agents and the others' alike (they sync)
  const lineList = (el) => (el?.value || "").split("\n").map((s) => s.trim()).filter(Boolean);
  body.querySelectorAll(".agent-charter").forEach((box) => {
    const id = box.dataset.charterId;
    const charterNote = box.querySelector(".charter-note");
    box.querySelector(".charter-save").onclick = async () => {
      const budget = box.querySelector(".charter-budget").value.trim();
      const charter = {
        ask_may_use: box.querySelector(".charter-ask").checked,
        role: box.querySelector(".charter-role").value,
        strengths: lineList(box.querySelector(".charter-strengths")),
        budget_usd: budget ? Number(budget) : null,
        pause_at_budget: box.querySelector(".charter-pause").checked,
      };
      const reads = box.querySelector(".charter-reads");
      if (reads) charter.read_commands = lineList(reads);
      const res = await post("/v1/agents/charter", { id, charter }, charterNote);
      if (res) {
        await load();
        note(document.querySelector(`.agent-charter[data-charter-id="${CSS.escape(id)}"] .charter-note`),
          `saved — ${res.charter.ask_may_use ? "Ask may use it" : "Ask won't use it"}`);
      }
    };
  });

  // envelopes — this machine's Claude Code and Codex agents
  body.querySelectorAll("[data-agent] .agent-envelope").forEach((box) => {
    const id = box.closest("[data-agent]").dataset.agent;
    const envNote = box.querySelector(".env-note");
    const reopen = async (text) => {
      await load();
      note(document.querySelector(`[data-agent="${CSS.escape(id)}"] .env-note`), text);
    };
    box.querySelectorAll(".env-network").forEach((r) => {
      r.onchange = () => { box.querySelector(".env-hosts-row").hidden = r.value !== "allowlist" || !r.checked; };
    });
    box.querySelector(".env-save").onclick = async () => {
      const network = box.querySelector(".env-network:checked")?.value || "open";
      const envelope = {
        network,
        hosts: network === "allowlist" ? lineList(box.querySelector(".env-hosts")) : [],
        write_paths: lineList(box.querySelector(".env-writes")),
        secrets: [...box.querySelectorAll(".env-secret:checked")].map((b) => b.value),
        // no switch where the sandbox is always on
        sandbox: box.querySelector(".env-sandbox")?.checked ?? true,
      };
      const had = data.agents.find((x) => x.agent.id === id)?.envelope?.envelope?.secrets || [];
      const added = envelope.secrets.filter((n) => !had.includes(n));
      if (added.length) {
        const ok = await confirmDanger({
          title: `Hand ${added.join(", ")} to this agent's runs?`,
          body: "Every command it runs can read them, and anything it can reach can be sent them. Fetch tasks never get them.",
          action: "hand them over",
        });
        if (!ok) return;
      }
      const res = await post("/v1/agents/envelope", { id, envelope }, envNote);
      if (res) reopen("saved — it applies from the next run");
    };
    const reset = box.querySelector(".env-reset");
    if (reset) reset.onclick = async () => {
      const ok = await confirmDanger({
        title: "Put this agent's envelope back to the default?",
        body: data.agents.find((x) => x.agent.id === id)?.envelope?.own_sandbox
          ? "The network closes, and it gets no secrets and no folders besides its own."
          : "The network opens, the sandbox goes off, and it gets no secrets and no folders besides its own.",
        action: "put it back",
      });
      if (ok && await post("/v1/agents/envelope", { id, envelope: null }, envNote)) reopen("back to the default");
    };
    box.querySelector(".env-secret-add").onclick = async () => {
      const name = box.querySelector(".env-secret-name").value.trim();
      const value = box.querySelector(".env-secret-value").value;
      if (!name || !value) { note(envNote, "give the secret a name and a value"); return; }
      const res = await post("/v1/agents/secrets", { name, value }, envNote);
      if (res) reopen(`${res.name} is sealed on this machine — tick it above and save to hand it to this agent`);
    };
    const forget = box.querySelector(".env-secret-forget");
    if (forget) forget.onclick = async () => {
      const name = await confirmDanger({
        title: "Forget a run secret?",
        body: `It's deleted from this machine's sealed secrets; agents that name it run without it. On this machine: ${(data.run_secrets || []).join(", ")}.`,
        action: "forget it",
        input: "its name",
      });
      if (!name) return;
      if (await post("/v1/agents/secrets", { name, value: "" }, envNote)) reopen(`${name} forgotten`);
    };
  });

  // fetch first, then act
  const go = body.querySelector("#chain-go");
  if (go) go.onclick = async () => {
    const chainNote = body.querySelector("#chain-note");
    const fetchText = body.querySelector("#chain-fetch").value.trim();
    const task = body.querySelector("#chain-task").value.trim();
    if (!fetchText || !task) { note(chainNote, "say what to fetch and what to do with it"); return; }
    const res = await post("/v1/agents/chain", {
      fetch: { agent: body.querySelector("#chain-fetch-agent").value, task: fetchText },
      act: {
        agent: body.querySelector("#chain-agent").value, task,
        needs: [...body.querySelectorAll(".chain-need:checked")].map((b) => b.value),
      },
    }, chainNote);
    if (res) { await load(); note(body.isConnected ? chainNote : document.querySelector("#chain-note"), "Handed on. Open Runs to follow it."); }
  };

  wireOrders(body, post, note);
}

/* standing orders: make one, and act on each */
function wireOrders(body, post, note) {
  body.querySelectorAll(".agent-orders").forEach((box) => {
    const agentId = box.dataset.ordersFor;
    const add = box.querySelector(".order-add");
    if (add) add.onclick = () => { ui.addingOrder = agentId; paint(); };
    const cancel = box.querySelector(".order-cancel");
    if (cancel) cancel.onclick = () => { ui.addingOrder = null; paint(); };
    const whenSel = box.querySelector(".order-when");
    const showWhen = () => box.querySelectorAll(".order-w").forEach((el) => {
      el.hidden = !el.classList.contains(`order-w-${whenSel.value}`);
    });
    if (whenSel) { whenSel.onchange = showWhen; showWhen(); }
    const create = box.querySelector(".order-create");
    if (create) create.onclick = async () => {
      const formNote = box.querySelector(".order-form-note");
      const v = (cls) => box.querySelector(cls)?.value.trim() || "";
      const order = {
        agent: agentId, name: v(".order-name"), objective: v(".order-objective"), report: v(".order-report"),
        needs: [...box.querySelectorAll(".order-need:checked")].map((b) => b.value),
      };
      const gap = Number(v(".order-gap")) || 60;
      const when = whenSel.value;
      if (when === "daily") order.schedule = { kind: "daily", at: v(".order-at"), tz: v(".order-tz") };
      else if (when === "weekly") order.schedule = { kind: "weekly", day: v(".order-day"), at: v(".order-at"), tz: v(".order-tz") };
      else if (when === "hours") order.schedule = { kind: "hours", every: Number(v(".order-every")) || 1 };
      else if (when === "episode") order.trigger = { kind: "episode", source: v(".order-source"), every_minutes: gap };
      else if (when === "notification") {
        order.trigger = { kind: "notification", origin: v(".order-origin"), key_prefix: v(".order-prefix"), every_minutes: gap };
      } else order.trigger = { kind: "topic", topic: v(".order-topic"), every_minutes: gap };
      const path = v(".order-procedure");
      if (path) order.procedure = { path };
      if (!order.name || !order.objective) { note(formNote, "give it a name and say what it's for"); return; }
      if (await post("/v1/orders", order, formNote)) { ui.addingOrder = null; await load(); }
    };
  });

  body.querySelectorAll("[data-order]").forEach((row) => {
    const id = row.dataset.order;
    const order = (data.orders || []).find((o) => o.order.id === id);
    if (!order) return;
    const rowNote = row.querySelector(".order-note");
    const at = (rest = "") => `/v1/orders/${encodeURIComponent(id)}${rest}`;
    const after = async (text) => {
      await load();
      note(document.querySelector(`[data-order="${CSS.escape(id)}"] .order-note`), text);
    };
    row.querySelector(".order-run").onclick = async () => {
      const card = await post(at("/run"), {}, rowNote);
      if (card) after(card.task?.status === "proposed" ? "Run requested. Open Decisions to approve it."
        : card.task?.status === "refused" ? `refused: ${card.task.error || "your rules don't allow it"}` : "a run was made");
    };
    // on, but for another node while its agent lives here: resumed here,
    // it moves here (never a pause first)
    const pausing = order.order.enabled && !order.resume_here;
    row.querySelector(".order-toggle").onclick = async () => {
      if (await post(at(pausing ? "/pause" : "/resume"), {}, rowNote)) {
        after(pausing ? "paused" : "resumed — its latest slot runs once");
      }
    };
    const inputs = row.querySelector(".order-inputs");
    if (inputs) inputs.onclick = async () => {
      const ok = await confirmDanger({
        title: "Ask the agent to check its procedure?",
        body: "Tell it what the procedure works on has changed: an agent run is made (decided by its rules) to " +
          "check the script and, if needed, fix it on a branch. A fix waits for your approval before it runs.",
        action: "ask it",
      });
      if (ok && await post(at("/inputs-changed"), {}, rowNote)) after("Requested. Open Runs to follow it.");
    };
    const review = row.querySelector(".order-review");
    if (review) review.onclick = () => reviewProcedure(row, at, post, note, after);
    row.querySelector(".order-delete").onclick = async () => {
      const ok = await confirmDanger({
        title: `Delete the order "${order.order.name}"?`,
        body: "It stops on every one of your machines. Its past runs and reports stay.",
        action: "delete",
      });
      if (!ok) return;
      try { await apiDelete(at()); await load(); } catch (err) { note(rowNote, `✗ ${err.message}`); }
    };
  });
}

async function reviewProcedure(row, at, post, note, after) {
  const box = row.querySelector(".order-review-box");
  const rowNote = row.querySelector(".order-note");
  box.hidden = false;
  box.innerHTML = `<p class="meta">Loading procedure changes…</p>`;
  let status, manifest;
  try {
    status = (await api(at())).procedure_status || {};
    if (!status.here) { box.innerHTML = `<p>Review this procedure on its agent's host.</p>`; return; }
    if (!status.head) throw new Error("No commit available");
    manifest = await api(`${at("/procedure")}?commit=${encodeURIComponent(status.head)}`);
  } catch { loadError(box, "procedure changes", () => reviewProcedure(row, at, post, note, after)); return; }
  const files = manifest.files || [];
  const seen = new Set();
  const unavailable = new Map(files.filter((f) => f.unavailable).map((f) => [f.index, f.unavailable]));
  const summary = status.commit === manifest.from && status.head === manifest.to ? status.pending : null;
  box.innerHTML = `
    ${status.enforced ? `<p class="meta">The sandbox holds its writes and network inside its envelope.</p>`
      : (status.notes || []).map((n) => `<p class="agent-hidden">${esc(n)}</p>`).join("")}
    <p>Reviewing <code>${esc(manifest.to)}</code>${manifest.from_missing ? ": the commit you approved before is no longer in the folder, so whole files are shown"
      : manifest.from ? ` against <code>${esc(manifest.from)}</code>` : ": no approved commit; whole files shown"}.</p>
    <p>${files.length} changed file${files.length === 1 ? "" : "s"}${summary?.files ? ` · +${esc(summary.added)} −${esc(summary.removed)} lines` : ""}.
      Unseen characters appear as ⟦U+…⟧.</p>
    <div class="procedure-review">
      <div class="procedure-files">${files.map((f) => {
        const counts = summary?.files?.find((s) => s.path === f.path);
        return `<button class="btn btn-quiet procedure-file" data-file="${f.index}">${marked(f.path)}${counts
          ? ` (+${esc(counts.added)} −${esc(counts.removed)})` : ""}${f.unavailable ? ` — ${esc(f.unavailable)}` : ""}</button>`;
      }).join("")}</div>
      <div class="procedure-content" aria-live="polite">Choose a file to read its change.</div>
    </div>
    <p class="procedure-unseen meta"></p>
    <button class="btn order-approve"></button>`;
  const approve = box.querySelector(".order-approve");
  const statusLine = box.querySelector(".procedure-unseen");
  const omissions = () => files.filter((f) => !seen.has(f.index) || unavailable.has(f.index));
  const update = () => {
    const missing = omissions();
    approve.textContent = missing.length ? `Approve ${manifest.to.slice(0, 12)} with ${missing.length} file${missing.length === 1 ? "" : "s"} not shown…`
      : `Approve ${manifest.to.slice(0, 12)}…`;
    statusLine.textContent = missing.length ? `Not shown: ${missing.map((f) => `${f.path} (${unavailable.get(f.index) || "not opened"})`).join("; ")}` : "Every changed file is shown.";
  };
  let selected = 0;
  const openFile = async (f) => {
    const turn = ++selected;
    const host = box.querySelector(".procedure-content");
    host.innerHTML = `<p>Loading ${marked(f.path)}…</p>`;
    try {
      const d = await api(`${at("/procedure")}?commit=${encodeURIComponent(manifest.to)}&file=${f.index}`);
      if (turn !== selected || !host.isConnected) return;
      if (d.from !== manifest.from || d.to !== manifest.to) throw new Error("Approved commit changed; reload review");
      if (d.unavailable) {
        unavailable.set(f.index, d.unavailable);
        host.innerHTML = `<h3>${marked(f.path)}</h3><p>${esc(d.unavailable)}</p>`;
      } else {
        unavailable.delete(f.index);
        seen.add(f.index);
        host.innerHTML = `<h3>${marked(f.path)}</h3>${d.is ? `<p class="meta">${esc(d.is)}</p>` : ""}<pre>${marked(d.text)}</pre>`;
      }
    } catch {
      if (turn !== selected) return;
      unavailable.set(f.index, "couldn't load");
      loadError(host, "this file's change", () => openFile(f));
    }
    update();
  };
  box.querySelectorAll(".procedure-file").forEach((b) => { b.onclick = () => openFile(files[Number(b.dataset.file)]); });
  update();
  if (files.length) openFile(files[0]);
  approve.onclick = async () => {
    const missing = omissions();
    const ok = await confirmDanger({
      title: `Approve commit ${manifest.to.slice(0, 12)}?`,
      body: `This exact commit will run on the order's schedule. ${status.enforced
        ? "Its envelope holds here." : "Its envelope is not held here; each run asks first."}`
        + (missing.length ? ` Not shown: ${missing.map((f) => `${f.path} (${unavailable.get(f.index) || "not opened"})`).join("; ")}.` : " Every changed file was shown."),
      action: missing.length ? `Approve with ${missing.length} file${missing.length === 1 ? "" : "s"} not shown` : "Approve commit",
    });
    if (ok && await post(at("/procedure"), { commit: manifest.to }, rowNote)) after("Approved — runs from its next slot");
  };
}

export async function mount(target, helpers) {
  ({ api, apiPost, apiDelete, confirmDanger } = helpers);
  if (location.hash === "#/agents/connections") { location.replace("#/integrations/apps"); return; }
  view = target;
  const wanted = location.hash;
  routePath = decodeURIComponent(location.hash.replace(/^#\/agents(?:\/|$)/, "").split("#")[0]);
  if (routePath.startsWith("#/agents")) routePath = "";
  view.classList.add("agents-view");
  view.innerHTML = `<h1 class="pagehead">Agents</h1>
    <nav class="view-links" aria-label="Agents views">${routePath ? `<a href="#/agents">All agents</a><a href="#/agents/decisions">Decisions</a>` : ""}
      ${(routePath && !agentViews.some(([key]) => routePath.startsWith(key)) ? [] : [["Activity", 0, 3], ["Setup", 3, 7]]).map(([name, from, to]) => `<span class="link-group" role="group" aria-label="${name}"><span class="link-label" aria-hidden="true">${name}</span>${
        agentViews.slice(from, to).map(([key, label]) => `<a href="${key === "connections" ? "#/integrations/apps" : `#/agents/${key}`}" ${routePath === key ? 'aria-current="page"' : ""}>${label}</a>`).join("")}</span>`).join("")}</nav>
    <div id="agents-body"><div class="loading">Loading agents…</div></div>`;
  await load();
  if (wanted === location.hash) focusHeading(view);
}
