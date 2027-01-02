// agent-tasks.js — what an agent was asked and what came of it: its tasks as a list of rows (Tasks on
// its page, and History for all agents), and one task whole, in the same place (daemon agents/work.rs).
// Both fetch for themselves and fill their own region. Going from the list to a task and back draws
// nothing again: agents.js asks `turnTo` first. What the vault holds the server leaves out.
import { esc, linked, marked, plain, report } from "/assets/words.js";
import { toldLine } from "/assets/agent-memory.js";
import { logRow } from "/assets/messages.js";

const enc = encodeURIComponent;

const WHICH = [["now", "Now"], ["finished", "Finished"], ["unfinished", "Didn't finish"], ["all", "All"]];
const NONE = { now: "Nothing under way.", finished: "Nothing finished yet.", unfinished: "Everything it ended, it finished." };
const STATE = { working: ["Working", "state-ok"], waiting: ["Waiting", ""], finished: ["Finished", "state-ok"],
  unfinished: ["Didn't finish", "state-bad"], stopped: ["Stopped", ""], declined: ["Not started", ""] };
// how it stands, where the state beside it has said all of it
const SAID = new Set(["Finished.", "Failed.", "Running.", "Cancelled.", "Waiting for your OK before it starts."]);
const more = (says) => (SAID.has(says) ? "" : says || "");
const going = (t) => t.state === "working" || t.state === "waiting";

/* ————— times, in words ————— */

/// How long it took: "40 sec", "18 min", "1 h 5 min", "2 days 3 h".
export function lasted(seconds) {
  const [min, hours] = [Math.round(seconds / 60), Math.floor(Math.round(seconds / 60) / 60)];
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} sec`;
  if (min < 60) return `${min} min`;
  if (hours < 24) return `${hours} h${min % 60 ? ` ${min % 60} min` : ""}`;
  const days = Math.floor(hours / 24);
  return `${days} day${days === 1 ? "" : "s"}${hours % 24 ? ` ${hours % 24} h` : ""}`;
}

/// The day a task ended, as a heading: Today, Yesterday, "Wed, Dec 30", with the year once the
/// same day could be this year's.
export function dayOf(at, now = new Date()) {
  const day = new Date(at);
  const before = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (day.toDateString() === now.toDateString()) return "Today";
  if (day.toDateString() === before.toDateString()) return "Yesterday";
  return day.toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric",
    ...(now - day < 300 * 864e5 ? {} : { year: "numeric" }) });
}
const hourOf = (at) => new Date(at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

/* ————— the list ————— */

const stateOf = (t) => {
  const [word, tone] = STATE[t.state] || ["", ""];
  return t.waiting_ok ? `<span class="zone-tag tag-now">Needs your OK</span>` : `<span class="run-state ${tone}">${word}</span>`;
};
const long = (t) => (t.seconds == null ? "" : t.state === "working" ? `${lasted(t.seconds)} so far` : `took ${lasted(t.seconds)}`);
const ASKED = { schedule: "on the schedule", agent: "asked by", app: "asked by" };

/// What came of it, in one run of text: how it stands where the state doesn't say it all, and how its
/// report begins.
function came(t) {
  if (t.report_closed) return [marked(more(t.says)), "Unlock the vault to read its report."].filter(Boolean).join(" ");
  let begins = t.excerpt ? plain(t.excerpt) : "";
  // a reason Hearthloom wrote begins small
  if (t.state !== "finished") begins = begins.replace(/^[a-z]/, (c) => c.toUpperCase());
  return [marked(more(t.says)), begins].filter(Boolean).join(" ");
}

/// One task. All of the row opens it; an address in its line opens by itself.
export function taskRow(t, base, named = false) {
  const facts = [stateOf(t), t.finished ? esc(hourOf(t.finished)) : "", long(t),
    t.checks ? `${Number(t.checks.passed)} of ${Number(t.checks.of)} checks passed` : "",
    ASKED[t.from?.kind] && t.from.name ? `${ASKED[t.from.kind]} ${marked(t.from.name)}` : ""].filter(Boolean);
  const text = came(t);
  return `<article class="run-row" data-task="${esc(t.id)}">
    <a class="run-open" href="${esc(base)}/${enc(t.id)}" aria-labelledby="run-${esc(t.id)}"></a>
    ${named ? `<p class="run-who">${marked(t.agent?.name)}</p>` : ""}
    <p class="run-line" id="run-${esc(t.id)}">${linked(t.line)}</p>
    <p class="run-facts">${facts.join(" · ")}</p>
    ${text ? `<p class="run-said">${text}</p>` : ""}</article>`;
}

/// The rows under the day each ended, those under way first.
export function taskRows(open, ended, base, named = false, now = new Date()) {
  let day = "";
  const heading = (title) => `<h3 class="run-day">${esc(title)}</h3>`;
  return (open.length ? heading("Now") : "") + open.map((t) => taskRow(t, base, named)).join("")
    + ended.map((t) => {
      const was = day;
      day = dayOf(t.finished, now);
      return (day === was ? "" : heading(day)) + taskRow(t, base, named);
    }).join("");
}

/// The region; `wireTasks` fills it. `agent` "" is every agent's.
export const tasksSection = (agent = "") => `<section class="agent-runs" data-tasks-of="${esc(agent)}">
  <div class="run-list"><div class="work-tabs" role="group" aria-label="Which tasks">${WHICH.map(([key, label]) =>
    `<button data-which="${key}" aria-pressed="false">${label} <span class="zone-count" hidden></span></button>`).join("")}</div>
    <div class="run-rows"><p class="meta">Loading…</p></div>
    <button class="btn btn-quiet run-earlier" data-act="earlier" hidden>Show earlier tasks</button></div>
  <div class="run-one" hidden></div></section>`;

/* ————— one task ————— */

// ids of what Hearthloom keeps, where a sentence of its own holds one
const IDS = /\s*\(?\b(?:at|ag|ao|ap|ep|nt|tk|qr|or|bd|en)_[0-9a-z]{6,}\b\)?/gi;

/// What a run read that isn't the owner's, in words; a page as its address.
export function readFrom(what) {
  const page = /^a web page \((https?:\/\/.+)\)$/is.exec(what)?.[1];
  // the record keeps 160 characters of one: cut, it would lead somewhere else
  if (page && page.length < 160) try { return linked(new URL(page).href); } catch { /* shown as it is */ }
  const fetched = /^what the fetch task (at_\w+) brought back$/.exec(what)?.[1];
  if (fetched) return `<a href="#/agents/runs/${enc(fetched)}">What another task brought back</a>`;
  const words = String(what || "").replace(/\s*\((?:mcp__\S+|WebFetch)\)/g, "").replace(IDS, "").trim();
  return marked(words.replace(/^./u, (c) => c.toUpperCase()));
}

const KIND = { note: ["A note", "#/notes/"], topic_page: ["A note", "#/notes/"], task: ["A task on your list", "#/desk/tasks/"] };
/// What a run wrote in Hearthloom; `names` has those that can be opened now, by id.
function wrote(o, names) {
  if (o.kind === "proposal") return `<a href="#/tend">A suggestion for your memories</a>`;
  const [kind, to] = KIND[o.kind] || ["A memory", "#/episode/"];
  const name = names[o.id];
  return name == null ? `${kind} you can't open now` : `${kind}: <a href="${to}${enc(o.id)}">${marked(plain(name) ? name : "Open it")}</a>`;
}

const SHOWN = 6;
/// Each thing once, the first few in sight and the rest folded.
function listOf(items, key) {
  const times = new Map();
  for (const i of items) times.set(i, (times.get(i) || 0) + 1);
  const rows = [...times].map(([html, n]) => `<li>${html}${n > 1 ? ` <span class="meta">(${n} times)</span>` : ""}</li>`);
  const rest = rows.slice(SHOWN);
  return `<ul class="run-things">${rows.slice(0, SHOWN).join("")}</ul>${rest.length
    ? `<details data-fold="${key}"><summary>${rest.length} more</summary><ul class="run-things">${rest.join("")}</ul></details>` : ""}`;
}

function costSays(cost) {
  if (!cost) return "";
  if (cost.usd == null) return "cost not known";
  const usd = cost.usd < 0.01 ? "less than $0.01" : `$${Number(cost.usd).toFixed(2)}`;
  return `${cost.unknown ? `at least ${usd}` : usd}${cost.estimated ? ", estimated from a subscription" : ""}`;
}

/// Who asked for it, and where that stands.
function askedBy(c) {
  const { kind, name } = c.from || {};
  const todo = c.todo && !String(c.todo.id).startsWith("ao_") ? `<a href="#/desk/tasks/${enc(c.todo.id)}">your task list</a>` : "";
  const who = kind === "schedule" ? `From the schedule <a href="#/agents/schedules">${marked(name)}</a>`
    : kind === "ask" ? `You asked for it in <a href="#/ask/${enc(c.task.ask_id)}">Ask</a>`
      : name ? `Asked by ${marked(name)}` : todo ? `From ${todo}` : "You asked for it";
  return who + (todo && !who.includes(todo) ? `, on ${todo}` : "");
}

/// An agent's report without the DONE or NOT DONE it begins with, which the state says (core
/// agent_log.rs `report_body`).
export function reportBody(text) {
  const t = String(text || "").trim();
  const begins = /^[^\p{L}\p{N}]*(?:not done|done)(?![\p{L}\p{N}])[*_)\]]*(?:[.:,;!]*[*_)\]]*(?=\s|$)(?:[ \t]*[-—–:](?=\s))?|[:—–])\s*/iu.exec(t);
  return begins ? t.slice(begins[0].length) : t;
}

const LONG = 900; // characters, or this many lines, from which a request is folded
const isLong = (text) => text.length > LONG || text.split("\n").length > 14;
const oneLine = (s) => String(s || "").replace(/\s+/g, " ").trim();

function checksPart(c) {
  const held = c.checks;
  if (!held?.checks?.length) return "";
  return `<h3>Checks</h3>${held.recipe ? `<p class="meta">From the recipe ${marked(held.recipe.title)}</p>` : ""}
    <ul class="run-checks">${held.checks.map((x) => {
      const yours = x.check.kind === "owner";
      const said = !x.answered ? (yours ? "" : "not checked") : x.passed == null ? "couldn't tell" : yours
        ? `you said ${x.passed ? "yes" : "no"}` : x.passed ? "passed" : "failed";
      const ask = yours && !x.answered && c.task.status === "done"
        ? `<span class="run-acts"><button class="btn btn-quiet" data-act="check" data-index="${Number(x.index)}" data-passed="1">Yes</button>
          <button class="btn btn-quiet" data-act="check" data-index="${Number(x.index)}">No</button></span>` : "";
      // "report.md is there" says it, and the check's name again would only repeat it
      const words = yours ? linked(x.check.question) : x.note ? linked(x.note) : `<code>${marked(x.check.path)}</code>`;
      return `<li>${words}${said ? ` <span class="${x.passed === true ? "state-ok" : x.passed === false ? "state-bad" : "meta"}">${said}</span>` : ""}${ask}</li>`;
    }).join("")}</ul><p class="meta run-not" role="alert" hidden></p>`;
}

/// What the owner decided about it, and what the rules did in their name.
function answersPart(c, when) {
  // an address in an action is no link: it may be what the owner said no to
  const what = (a) => marked(a.summary);
  const all = (c.approvals || []).filter((a) => a.status !== "pending").reverse();
  const byYou = all.filter((a) => a.decided_by?.startsWith("human:"));
  const denied = all.filter((a) => !byYou.includes(a) && a.status === "denied" && a.kind !== "dispatch");
  const itself = all.filter((a) => !byYou.includes(a) && a.status !== "denied" && a.kind !== "dispatch");
  const said = (a) => (a.kind === "dispatch" ? ["You let it start", "You didn't let it start"] : ["You allowed", "You didn't allow"])[a.status === "denied" ? 1 : 0];
  const row = (a) => `<li><span class="${a.status === "denied" ? "state-bad" : "state-ok"}">${said(a)}</span>
    ${a.kind === "dispatch" ? "" : what(a)} <span class="meta">${esc(when(a.decided_at || a.created_at))}</span></li>`;
  return (byYou.length ? `<h3>What it asked you</h3><ul class="run-things">${byYou.map(row).join("")}</ul>` : "")
    + (denied.length ? `<h3>What your rules didn't allow</h3>${listOf(denied.map(what), "denied")}` : "")
    + (itself.length ? `<details data-fold="did"><summary>${itself.length} action${itself.length === 1 ? "" : "s"} your rules allowed</summary>
      <ul class="run-things">${itself.map((a) => `<li>${what(a)}</li>`).join("")}</ul></details>` : "");
}

function messagesPart(log, c, when) {
  if (!log) return `<h3>What it told you</h3><p class="meta">Couldn't load its messages. <button class="linkish" data-act="again">Try again</button></p>`;
  const old = c.times.finished && Date.now() - new Date(c.times.finished) > log.keep_days * 864e5;
  if (!log.messages.length) return old && c.times.started ? `<h3>What it told you</h3><p class="meta">Its messages are kept for ${Number(log.keep_days)} days.</p>` : "";
  return `<h3>What it told you</h3>${[...log.messages].reverse().map((m) => logRow(m, when, false, c.task.request)).join("")}`;
}

/// One task in parts, [name, HTML]; one with nothing in it is "". `log`: its messages (null: they couldn't
/// be read), `names`: what it wrote, by id.
export function taskParts(c, { log = { messages: [] }, names = {}, when = (t) => t, approvalRows = () => "", base = "" } = {}) {
  const t = c.task;
  const pending = (c.approvals || []).filter((a) => a.status === "pending");
  const starts = pending.some((a) => a.kind === "dispatch");
  const { created, started, finished, seconds } = c.times;
  const at = finished ? when(finished) : started ? `since ${when(started)}` : `asked ${when(created)}`;
  const facts = [stateOf({ ...c, waiting_ok: pending.length > 0 }), esc(at), long({ state: c.state, seconds }),
    going(c) && c.cost?.usd == null ? "" : costSays(c.cost)].filter(Boolean);
  const head = `<h2 class="run-title" tabindex="-1">${linked(c.line)}</h2>
    <p class="run-facts">${facts.join(" · ")}</p>
    <p class="run-facts">${base === "#/agents/runs" && c.agent ? `<a href="#/agents/${enc(c.agent.id)}">${marked(c.agent.name)}</a> · ` : ""}${askedBy(c)}</p>
    ${more(c.says) ? `<p class="run-says">${linked(c.says)}</p>` : ""}
    ${c.offline ? `<p class="run-says">Its computer, ${marked(c.offline.node)}, hasn't been heard from since ${esc(when(c.offline.since))}. It goes on when that is back.</p>` : ""}
    ${going(c) && c.agent && !starts ? `<button class="btn btn-quiet" data-act="stop">Stop this task</button><p class="meta run-not" role="alert" hidden></p>` : ""}`;

  // a task that waits for its OK shows the request, and what it will be told, where that is given
  const whole = oneLine(t.request) !== oneLine(c.line) && !starts;
  const asked = whole ? `<h3>What was asked</h3><div class="run-asked${isLong(t.request) ? " is-folded" : ""}">${linked(t.request)}</div>
    ${isLong(t.request) ? `<button class="linkish" data-act="whole">Show all of it</button>` : ""}` : "";

  const said = reportBody(t.result);
  const why = t.status !== "done" && t.error && !going(c) && !String(c.says).toLowerCase().includes(oneLine(t.error).toLowerCase()) ? t.error : "";
  const came = c.report_closed ? `<h3>Its report</h3><p>Unlock the vault to read its report.</p>`
    : (why ? `<h3>${c.state === "unfinished" ? "What went wrong" : "Why it ended"}</h3><p class="run-why">${linked(why.replace(/^[a-z]/, (l) => l.toUpperCase()))}</p>` : "")
      + (t.result ? `<h3>Its report</h3><div class="md run-report">${said ? report(said) : "<p>It said no more than that.</p>"}</div>` : "")
      + (c.report && t.result ? `<a class="section-link" href="#/episode/${enc(c.report.episode)}">Open it in Memories</a>` : "");

  const next = (c.next || []).length ? `<h3>What came next</h3>${c.next.map((n) =>
    taskRow(n, n.agent?.id ? `#/agents/${enc(n.agent.id)}/tasks` : "#/agents/runs", n.agent?.id !== c.agent?.id)).join("")}` : "";

  // a run that reached the vault: what else it holds stays shut with its report
  const shut = c.report_closed;
  const read = shut ? [] : (t.inputs || []).map((i) => readFrom(i.what));
  const made = shut ? [] : (t.outputs || []).map((o) => wrote(o, names));
  const things = (read.length ? `<h3>What it read from outside</h3>${listOf(read, "read")}` : "")
    + (made.length ? `<h3>What it wrote in Hearthloom</h3>${listOf(made, "wrote")}` : "");
  const extra = !starts && t.brief && oneLine(t.brief) !== oneLine(t.request);
  const told = shut ? "" : c.brief_closed && !starts ? `<h3>What it was told</h3><p>Unlock the vault to read it.</p>${toldLine(t.told)}`
    : (extra || t.brief_limited ? `<details data-fold="told"><summary>What it was told${c.note_sent ? ", with the task's note" : ""}</summary>
    ${t.brief_limited ? `<p class="agent-limited">${marked(t.brief_limited)}</p>` : ""}${extra ? `<div class="run-told">${linked(t.brief)}</div>` : ""}${toldLine(t.told)}</details>` : toldLine(t.told));

  return [["head", head], ["decide", pending.length ? approvalRows(pending) : ""], ["asked", asked], ["came", came],
    ["checks", checksPart(c)], ["next", next], ["messages", messagesPart(log, c, when)],
    ["answers", shut ? "" : answersPart(c, when)], ["things", things], ["told", told]];
}

/* ————— the region, alive ————— */

const chosen = {}; // which tasks each list shows, as long as the page is open
let place = null;

/// Show another of this list's tasks, or the list itself ("") , where it stands. False when that list isn't
/// the one on the page.
export function turnTo(agent, task) {
  if (!place?.el.isConnected || place.el.dataset.tasksOf !== agent) return false;
  place.show(task);
  return true;
}

/// Change what is in `host` without moving what is being read: the row in sight and the focus stay.
function still(host, change) {
  const top = (n) => n.getBoundingClientRect().top;
  const row = (id) => id && [...host.querySelectorAll("[data-task]")].find((n) => n.dataset.task === id);
  const held = top(host) < 0 && [...host.querySelectorAll("[data-task]")].find((n) => top(n) >= 0);
  const was = held && { id: held.dataset.task, top: top(held) };
  const focus = host.contains(document.activeElement) && document.activeElement.closest("[data-task]")?.dataset.task;
  change();
  if (was && row(was.id)) window.scrollBy(0, top(row(was.id)) - was.top);
  if (focus) row(focus)?.querySelector(".run-open").focus({ preventScroll: true });
}

/// `task`: the one the address names, or "".
export function wireTasks(body, task, helpers) {
  const el = body.querySelector("[data-tasks-of]");
  place = el && wire(el, helpers);
  return place?.show(task);
}

function wire(el, { api, apiPost, when, approvalRows, wireApprovals }) {
  const agent = el.dataset.tasksOf;
  const base = agent ? `#/agents/${enc(agent)}/tasks` : "#/agents/runs";
  const list = el.querySelector(".run-list"), rows = el.querySelector(".run-rows");
  const earlier = el.querySelector(".run-earlier"), one = el.querySelector(".run-one");
  let which = chosen[agent] || "all";
  let open = [], ended = [], next = null, counts = null, drawn = "";
  let reading = 0, looking = 0, showing = "", card = null, parts = {}, timer, y = 0;
  const here = () => el.isConnected;
  const sentence = (err) => `${esc(err.message.replace(/^./u, (c) => c.toUpperCase()).replace(/\.?$/, "."))}`;

  /* the list */
  const draw = () => {
    const all = counts.now + counts.finished + counts.unfinished;
    el.querySelector(".work-tabs").hidden = !all;
    el.querySelectorAll("[data-which]").forEach((b) => {
      b.setAttribute("aria-pressed", String(b.dataset.which === which));
      const n = b.dataset.which === "all" ? all : counts[b.dataset.which];
      b.querySelector(".zone-count").textContent = n;
      b.querySelector(".zone-count").hidden = !n;
    });
    const html = taskRows(open, ended, base, !agent) || `<p class="meta">${all ? NONE[which]
      : `No tasks yet. Give ${agent ? "it" : "an agent"} one from <a href="#/desk">your Desk</a>.`}</p>`;
    if (html !== drawn) still(rows, () => { rows.innerHTML = drawn = html; });
    earlier.hidden = !next;
  };
  const read = async (older = false) => {
    const mine = ++reading;
    const query = new URLSearchParams({ state: which, limit: "25", ...(agent && { agent }), ...(older && next && { before: next }) });
    const from = document.activeElement === earlier;
    earlier.disabled = true;
    try {
      const page = await api(`/v1/agents/tasks?${query}`);
      if (mine !== reading || !here()) return;
      const first = older && page.tasks[0]?.id;
      if (older) {
        ended = [...ended, ...page.tasks];
        next = page.next;
      } else {
        open = page.open;
        // the pages shown below this one stay, where it still reaches them
        const at = ended.findIndex((t) => t.id === page.tasks.at(-1)?.id);
        next = at < 0 ? page.next : next;
        ended = at < 0 ? page.tasks : [...page.tasks, ...ended.slice(at + 1)];
      }
      counts = page.counts;
      el.querySelector(".run-failed")?.remove();
      draw();
      earlier.disabled = false;
      // the last page: the button goes, and the reading goes on at the first of it
      if (from && next) earlier.focus({ preventScroll: true });
      else if (from) rows.querySelector(`[data-task="${first}"] .run-open`)?.focus({ preventScroll: true });
    } catch (err) {
      if (mine !== reading || !here() || (!older && counts && ended.length)) return; // what is shown stays
      el.querySelector(".run-failed")?.remove();
      if (!older) rows.innerHTML = drawn = "";
      earlier.insertAdjacentHTML("beforebegin", `<p class="meta run-failed" role="alert">Couldn't load the tasks. ${sentence(err)}
        <button class="linkish" data-act="${older ? "earlier" : "reload"}">Try again</button></p>`);
    } finally {
      if (mine === reading) { earlier.disabled = false; watch(); }
    }
  };

  /* one task */
  const look = async (id) => {
    const c = await api(`/v1/agents/tasks/${enc(id)}`);
    const wanted = (c.task.outputs || []).map((o) => o.id).filter((i) => !i.startsWith("qr_"));
    const of = c.agent ? `&agent=${enc(c.agent.id)}` : "";
    const [log, found] = await Promise.all([api(`/v1/agents/log?about=${enc(id)}${of}&limit=50`).catch(() => null),
      wanted.length ? api(`/v1/resolve?ids=${enc([...new Set(wanted)].slice(0, 24).join(","))}`).catch(() => null) : null]);
    return [c, taskParts(c, { log, names: Object.fromEntries((found?.refs || []).map((r) => [r.id, r.label])), when, approvalRows, base })];
  };
  const turnOver = (html) => {
    list.hidden = true;
    one.hidden = false;
    one.innerHTML = `<nav class="view-links"><a href="${base}"><span aria-hidden="true">‹</span>&nbsp;All tasks</a></nav>${html}`;
    if (el.getBoundingClientRect().top < 0) el.scrollIntoView({ block: "start" });
  };
  // only what changed is drawn: what was opened stays open
  const fill = (made) => {
    const had = one.contains(document.activeElement);
    for (const [key, html] of made) {
      if (parts[key] === html) continue;
      const part = one.querySelector(`[data-part="${key}"]`);
      const opened = [...part.querySelectorAll("details[open][data-fold]")].map((d) => d.dataset.fold);
      const whole = part.querySelector(".run-asked") && !part.querySelector(".is-folded");
      part.innerHTML = parts[key] = html;
      part.hidden = !html;
      part.querySelectorAll("[data-fold]").forEach((d) => { d.open = opened.includes(d.dataset.fold); });
      if (whole) unfold(part);
    }
    wireApprovals(one.querySelector('[data-part="decide"]'), apiPost, again);
    if (had && !one.contains(document.activeElement)) one.querySelector(".run-title")?.focus({ preventScroll: true });
  };
  const unfold = (part) => {
    part.querySelector(".run-asked").classList.remove("is-folded");
    part.querySelector('[data-act="whole"]')?.remove();
  };
  const again = async () => {
    const mine = ++looking;
    try {
      const [c, made] = await look(showing);
      if (mine !== looking || !here()) return;
      card = c;
      fill(made);
    } catch { /* what is shown stays, and the next look tries again */ }
    if (mine === looking) watch();
  };
  const show = async (id) => {
    const from = showing;
    const mine = ++looking;
    clearTimeout(timer);
    if (!list.hidden && id) y = window.scrollY;
    showing = id;
    card = null;
    if (!id) {
      one.hidden = true;
      one.replaceChildren();
      list.hidden = false;
      if (!counts) return read();
      if (from) {
        window.scrollTo(0, y);
        const row = [...rows.querySelectorAll("[data-task]")].find((n) => n.dataset.task === from);
        const at = row?.getBoundingClientRect();
        // the browser's own Forward moves the page before it says so
        if (at && (at.top < 0 || at.bottom > window.innerHeight)) row.scrollIntoView({ block: "center" });
        row?.querySelector(".run-open").focus({ preventScroll: true });
      }
      return read(); // it may have gone on meanwhile
    }
    // the list stays in sight until the task is here, unless that takes long
    const slow = setTimeout(() => turnOver(`<p class="meta">Loading…</p>`), counts && !list.hidden ? 300 : 0);
    try {
      const [c, made] = await look(id);
      if (mine !== looking || !here()) return undefined;
      card = c;
      parts = {};
      clearTimeout(slow);
      turnOver(made.map(([key]) => `<section data-part="${key}" hidden></section>`).join(""));
      fill(made);
      one.querySelector(".run-title").focus({ preventScroll: true });
      watch();
    } catch (err) {
      if (mine !== looking || !here()) return undefined;
      turnOver(`<p role="alert">${err.status === 400 ? "This task isn't here any more." : sentence(err)}</p>
        ${err.status === 400 || err.status === 403 ? "" : `<button class="btn btn-quiet" data-act="reopen">Try again</button>`}`);
    } finally { clearTimeout(slow); }
    return undefined;
  };

  /// A task under way is looked at every 5 seconds, a list that has one every 15, while the page is in sight.
  function watch() {
    clearTimeout(timer);
    const wait = showing ? card && going(card) && 5000 : open.length && 15000;
    if (wait) timer = setTimeout(() => (!here() ? undefined : document.hidden ? watch() : showing ? again() : read()), wait);
  }

  /// Something the owner pressed: what goes wrong is said beside it.
  const press = async (button, path, sent) => {
    const note = button.closest("section").querySelector(".run-not");
    button.disabled = true;
    try { await apiPost(path, sent); await again(); } catch (err) {
      note.hidden = false;
      note.innerHTML = sentence(err);
    }
    button.disabled = false;
  };
  const url = (what) => `/v1/agents/tasks/${enc(showing)}/${what}`;
  const acts = {
    earlier: () => read(true),
    reload: () => read(),
    reopen: () => show(showing),
    again,
    whole: (b) => { const part = b.closest("section"); const asked = part.querySelector(".run-asked"); unfold(part); asked.tabIndex = -1; asked.focus({ preventScroll: true }); },
    stop: (b) => press(b, url("cancel"), {}),
    check: (b) => press(b, url("checks"), { index: Number(b.dataset.index), passed: b.dataset.passed === "1" }),
  };
  el.onclick = (event) => {
    const button = event.target.closest("button");
    if (button?.dataset.which && button.dataset.which !== which) {
      which = chosen[agent] = button.dataset.which;
      open = []; ended = []; next = null;
      el.querySelectorAll("[data-which]").forEach((b) => b.setAttribute("aria-pressed", String(b === button)));
      return read();
    }
    return acts[button?.dataset.act]?.(button);
  };
  // a link in what is folded away, reached with the keyboard
  one.addEventListener("focusin", (event) => {
    const asked = event.target.closest(".run-asked.is-folded");
    if (asked) unfold(asked.closest("section"));
  });
  return { el, show };
}
