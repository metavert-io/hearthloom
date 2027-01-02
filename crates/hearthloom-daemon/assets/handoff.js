// handoff.js — the Desk's list as the place work is asked for: whose turn each to-do is (yours, an
// agent's, or agents among themselves), and giving one to an agent. The owner picks an agent, or lets
// AI choose the agent; the choice is remembered on the server, so it is the default on every device.
import { vaultEpoch } from "/assets/configuration.js";
import { containDialog } from "/assets/dialogs.js";
import { taskDraft, taskNote } from "/assets/notes.js";
import { agentMark } from "/assets/supervision.js";
import { esc, linked, marked } from "/assets/words.js";

export const loadHandoffs = (api) => api("/v1/tasks/handoffs");

const UNDER_WAY = ["choosing", "given", "needs_you", "queued", "running"];

// Where a handed-over to-do stands: words, tone, and where a click goes.
function standing(h) {
  const who = h.agent || "The agent";
  const work = h.agent_id && !h.pull ? `#/agents/${encodeURIComponent(h.agent_id)}` : "#/agents";
  const results = h.agent_id && !h.pull ? `${work}/tasks${h.job ? `/${encodeURIComponent(h.job)}` : ""}` : "";
  return {
    choosing: ["AI is choosing the agent…", "", ""],
    given: ["Handed over", "", work],
    waiting: [`${who} hasn't picked it up`, "", ""],
    picked_up: [`${who} is working on it`, "tag-ok", ""],
    needs_you: [`${who} needs you`, "tag-now", "#/agents/decisions"],
    queued: [`${who}: waiting to start`, "", `${work}/work`],
    running: [`${who} is working on it`, "tag-ok", `${work}/work`],
    done: [`${who} finished`, "tag-ok", results],
    check: [`${who} finished: check it`, "tag-now", results],
    not_yet: [`${who} finished, you said no`, "tag-bad", results],
    unproven: [`${who} finished, but the file isn't there`, "tag-bad", results],
    not_done: [`${who} says it's not done`, "tag-bad", results],
    failed: h.agent ? [`${who} couldn't finish`, "tag-bad", results] : ["Ask couldn't finish", "tag-bad", ""],
    refused: [`${who} isn't allowed to`, "tag-bad", results],
    cancelled: [`${who}: stopped`, "", results],
    reopened: [h.agent ? `Reopened: ${who} had finished` : "Reopened", "", results],
    answered: ["Ask replied instead: read it", "tag-now", "ask"],
    no_agent: ["No agent fits this", "tag-bad", "#/agents/add"],
  }[h.state] || ["", "", ""];
}

const chipOf = (h) => {
  const [text, tone, link] = h ? standing(h) : [];
  const title = h?.note ? ` title="${esc(h.note)}"` : "";
  return !text ? "" : link === "ask"
    ? `<button class="zone-tag ${tone} handoff-ask" data-ask="${esc(h.ask_id)}">${esc(text)}</button>`
    : link ? `<a class="zone-tag ${tone}" href="${esc(link)}"${title}>${esc(text)}</a>`
      : `<span class="zone-tag ${tone}"${title}>${esc(text)}</span>`;
};

/// WHAT SAVING A PROPOSAL STORES, all of it, as its card shows it (http.rs `resolve_quarantine`): its
/// title, `text` and `note`; without a `text`, the whole of what was sent, so every field is shown by its name.
/// It shows as it was written: drawn as Markdown, some of it wouldn't be seen. Only the pages Hearthloom
/// writes itself are drawn.
export function proposalBody(p, md) {
  const c = p.content;
  const drawn = p.kind === "topic_page" && p.actor === "agent:consolidation";
  const body = (text) => drawn ? `<div class="md">${md(text)}</div>` : `<div class="as-written">${linked(text)}</div>`;
  if (!c || typeof c !== "object") return body(String(c ?? ""));
  const said = (v) => typeof v === "string" ? v : JSON.stringify(v);
  if (typeof c.text === "string") {
    const title = typeof c.title === "string" && !c.text.startsWith(c.title) ? c.title : "";
    const note = typeof c.note === "string" && c.note.trim() ? c.note : "";
    return `${title ? `<p><b>${marked(title)}</b></p>` : ""}${body(c.text)}
      ${note ? `<p class="meta">Its note:</p>${body(note)}` : ""}
      ${p.reads_like_work && c.done_when ? `<p class="meta">Done when: ${marked(said(c.done_when))}</p>` : ""}`;
  }
  return Object.entries(c).filter(([k, v]) => k !== "kind" || v !== p.kind)
    .map(([k, v]) => `<p class="as-written"><span class="meta">${marked(k)}:</span> ${linked(said(v))}</p>`).join("");
}

/// The hand-over controls of one to-do's row: where it stands, the button that gives it, and, while
/// an agent has it, the one that takes it back.
export function handoffControls(task, data) {
  if (task.kind === "workout") return "";
  const h = data?.tasks?.[task.id];
  const name = esc((task.line ?? task.description).slice(0, 80));
  const give = h && (UNDER_WAY.includes(h.state) || h.state === "done") ? ""
    : `<button class="give-btn" data-give="${esc(task.id)}"
    title="Give this to an agent" aria-label="Give to an agent: ${name}">${agentMark}</button>`;
  const back = h?.side === "agent" && !["done", "choosing"].includes(h.state)
    ? `<button class="give-btn" data-back="${esc(task.id)}" title="Take it back" aria-label="Take back: ${name}">${backMark}</button>` : "";
  return `<span class="handoff" data-handoff="${esc(task.id)}">${chipOf(h)}${give}${back}</span>`;
}

const backMark = `<svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6L4.5 10.5 9 15M5 10.500h9a5 5 0 0 1 0 10h-3"/></svg>`;

/* ————— whose turn ————— */

/// The list's three parts. A to-do is the owner's unless an agent has it.
export function groups(tasks, data) {
  const withAgent = (t) => data?.tasks?.[t.id]?.side === "agent";
  return { mine: tasks.filter((t) => !withAgent(t)), agents: tasks.filter(withAgent),
    other: data?.other || [], own: [...(data?.own_tasks || []), ...(data?.own || [])] };
}

/// The switch between them, with how many each holds.
export function workTabs(parts, current) {
  const tabs = [["mine", "Mine", parts.mine.length], ["agents", "With agents", parts.agents.length + parts.other.length],
    ["own", "Agents' own", parts.own.length]];
  return `<div class="work-tabs" role="group" aria-label="Whose to-dos">${tabs.map(([id, name, n]) =>
    `<button data-tab="${id}" aria-pressed="${id === current}">${name} <span class="zone-count">${n}</span></button>`).join("")}</div>`;
}

/// What agents said to each other about a piece of work, inside its row.
export const stepsOf = (h) => (h?.steps || []).map((s) => `<a class="work-step" href="#/agents/messages">${
  esc(s.between.join(" and "))}: ${s.messages} message${s.messages === 1 ? "" : "s"}</a>`).join("");

const FROM = { ask: "asked through Ask", schedule: "on a schedule", agents: "" };

/// Work asked of agents that isn't a to-do.
export const otherRow = (h) => `<li class="home-task work-row"><span class="work-what">${esc(h.what)}${
  FROM[h.from] ? ` <span class="meta">${FROM[h.from]}</span>` : ""}${stepsOf(h)}</span>${chipOf(h)}</li>`;

// Where a task an agent made stands: a note to itself and a proposal have words of their own.
const madeChip = (t) => t.kind === "proposal" ? `<span class="zone-tag">Suggested</span>`
  : t.state === "to_do" ? `<span class="zone-tag">Not started</span>`
    : chipOf({ ...t, agent: t.kind === "note" ? t.by : t.for, agent_id: t.kind === "note" ? null : t.for_id });

const LONG = 160;

/// A task an agent made: what, whose, for whom, how it stands, and the owner's two answers.
const madeRow = (t) => {
  const whom = t.kind === "note" ? "itself" : t.kind === "proposal" ? "you" : t.for;
  const name = esc(t.what.slice(0, 80));
  const rest = [t.what.length > LONG ? t.what : "", t.done_when ? `Done when: ${t.done_when}` : ""].filter(Boolean);
  const [take, drop] = t.kind === "proposal" ? ["Add to my list", "Dismiss"] : ["Make it mine", t.job ? "Stop" : "Dismiss"];
  return `<li class="home-task work-row"><span class="work-what">${esc(t.what.length > LONG ? `${t.what.slice(0, LONG)}…` : t.what)}
    <span class="meta">${esc(`${t.by}, for ${whom}`)}</span>${rest.length
      ? `<details class="work-more"><summary class="meta">More</summary>${rest.map((r) => `<p>${esc(r)}</p>`).join("")}</details>` : ""}${stepsOf(t)}</span>${madeChip(t)}
    <button class="give-btn" data-own="${esc(t.id)}" data-do="take-back" title="${take}" aria-label="${take}: ${name}">${t.kind === "proposal" ? addMark : backMark}</button>
    <button class="give-btn" data-own="${esc(t.id)}" data-do="dismiss" title="${drop}" aria-label="${drop}: ${name}">${dropMark}</button></li>`;
};

const addMark = `<svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>`;
const dropMark = `<svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7l10 10M17 7L7 17"/></svg>`;

/// Agents' own: a task one made, or what they are settling between themselves.
export const ownRow = (t) => t.kind ? madeRow(t) : `<li class="home-task work-row"><a href="#/agents/messages"><span class="work-what">${
  esc(t.about || "A conversation")}<span class="meta">${esc(t.between.join(" and "))}</span></span></a>
  <span class="zone-tag">${t.messages} message${t.messages === 1 ? "" : "s"}</span></li>`;

/// What to say where a part is empty.
export const EMPTY = { mine: "Nothing for you to do.", agents: "Nothing is with an agent.",
  own: "Your agents have nothing of their own under way." };

// What the dialog starts with: the line, what a phone's reminder holds below it, the items still open.
const words = (task, rest) => {
  const items = task.kind === "checklist" ? (task.payload?.items || []).filter((i) => !i.done) : [];
  return (task.line ?? task.description) + (rest ? `\n\n${rest}` : "") + items.map((i) => `\n- ${i.text ?? i.label ?? i.name ?? ""}`).join("");
};

// what decides which rows a part shows: when it changes, the list is drawn again
const layout = (d) => JSON.stringify([Object.entries(d?.tasks || {}).map(([id, h]) => [id, h.side, h.steps]).sort(),
  (d?.other || []).map((o) => [o.id, o.state]), (d?.own || []).map((o) => [o.thread, o.messages]),
  (d?.own_tasks || []).map((o) => [o.id, o.state, o.steps])]);

const watching = new WeakMap(); // a list drawn again replaces its watcher

/// Wire every row under `host`, and keep the ones under way current while it is on screen. `moved`
/// is called when one changed hands or finished, so the list can be drawn again.
export function wireHandoffs(host, tasks, data, { api, apiPost, moved = () => {} }) {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  let timer, due = false; // it changed while something typed or opened held it still: drawn again after
  const wire = () => {
    host.querySelectorAll("[data-give]").forEach((b) => {
      b.onclick = async () => {
        if (await openGive(byId.get(b.dataset.give), { api, apiPost })) refresh();
      };
    });
    host.querySelectorAll("[data-back]").forEach((b) => {
      b.onclick = async () => {
        b.disabled = true;
        try { await apiPost(`/v1/tasks/${encodeURIComponent(b.dataset.back)}/take-back`, {}); } catch { /* it moved on: the refresh shows where to */ }
        refresh();
      };
    });
    host.querySelectorAll("[data-own]").forEach((b) => {
      b.onclick = async () => {
        b.disabled = true;
        try { await apiPost(`/v1/tasks/${encodeURIComponent(b.dataset.own)}/${b.dataset.do}`, {}); } catch { /* it moved on: the refresh shows where to */ }
        await refresh();
        b.disabled = false; // still there: it can be tried again
      };
    });
    host.querySelectorAll(".handoff-ask").forEach((b) => {
      b.onclick = (e) => {
        e.stopPropagation(); // the Ask panel closes on a click outside it
        window.dispatchEvent(new CustomEvent("hearthloom-open-ask", { detail: b.dataset.ask }));
      };
    });
  };
  const me = {};
  watching.set(host, me);
  const mine = () => host.isConnected && watching.get(host) === me;
  const again = () => {
    clearTimeout(timer);
    const states = Object.values(data?.tasks || {}).filter((h) => h.side === "agent").map((h) => h.state);
    if (data?.other?.length || (data?.own_tasks || []).some((t) => t.job) || states.some((s) => s !== "waiting")) timer = setTimeout(refresh, 5000);
    else if (due) timer = setTimeout(refresh, 5000);
    else if (states.length) timer = setTimeout(refresh, 20000); // a connected app looks when it looks
  };
  const refresh = async () => {
    if (!mine()) return;
    const before = layout(data);
    try { data = await loadHandoffs(api); } catch { /* keep what's shown; the next look tries again */ }
    if (!mine()) return;
    due ||= layout(data) !== before;
    if (due && !document.querySelector(".give-card") && !host.querySelector(".editing, .task-drawer[open]")) { moved(); return; }
    host.querySelectorAll("[data-handoff]").forEach((el) => {
      const html = handoffControls(byId.get(el.dataset.handoff), data);
      const now = document.createElement("template");
      now.innerHTML = html;
      if (now.content.firstChild.isEqualNode(el)) return;
      const focused = el.contains(document.activeElement);
      const fresh = now.content.firstChild;
      el.replaceWith(fresh);
      if (focused) fresh.querySelector("a, button")?.focus();
    });
    wire();
    again();
  };
  wire();
  again();
}

/* ————— a task somebody suggests for an agent (supervision.js `jobCard`) ————— */

const jobUrl = (id) => `/v1/tasks/proposals/${encodeURIComponent(id)}`;
// The ones whose instructions are open, as they were read. A list drawn again opens them again; a vault
// that turned forgets them.
const reading = new Map();
let readAt = null;
let answer = null; // the last one: what it says above the list, until when, and where the focus goes
let settled = -Infinity; // when the list last closed up over an answered one
const QUIET = 600; // ms: the second half of a double click must not answer the card that took its place

const stillWaits = async (api, id) => ((await api("/v1/tasks/proposals")).proposals || []).some((p) => p.id === id);

/// Whether the agent's rules turned it down: how its job stands is in `task`.
const wasRefused = (made) => made.task?.status === "refused";

/// What came of giving one, in words.
function startedSays(name, made) {
  const said = made.choosing ? "AI is choosing the agent."
    : made.waiting ? `${name} sees it the next time it looks at its tasks.`
      : made.task?.status === "proposed" ? `${name} has it, and its rules ask for your OK before it starts.`
        : wasRefused(made) ? `${name} isn't allowed to do this, so nothing started. The task is on your list.`
          : `${name} has it.`;
  return made.note_left ? `${said} ${made.note_left}` : said;
}

/// Draw a list that holds suggested tasks with `draw`, and make them work. What was open stays open, and
/// the focus stays on its card. `answered` is called after an answer ({given} or {mine} when it became a
/// task) and draws the page again through here.
export function drawJobs(host, draw, { api, apiPost, answered }) {
  if (readAt !== vaultEpoch()) { reading.clear(); readAt = vaultEpoch(); }
  const on = host.contains(document.activeElement) ? document.activeElement : null;
  const from = on?.closest("[data-job]") && { id: on.closest("[data-job]").dataset.job, act: on.dataset.act };
  draw();
  const cards = [...host.querySelectorAll("[data-job]")];
  for (const id of reading.keys()) if (!cards.some((c) => c.dataset.job === id)) reading.delete(id);
  cards.forEach((card, at) => wireJob(card, { api, apiPost, done: async (says, end = {}) => {
    reading.delete(card.dataset.job);
    answer = { says, until: Date.now() + 20000, at };
    await answered(end);
  } }));
  if (answer && Date.now() < answer.until) {
    const said = document.createElement("p");
    said.className = "meta job-said";
    said.setAttribute("role", "status");
    const head = host.querySelector(".zone-head, .section-title");
    if (head) head.after(said); else host.prepend(said);
    setTimeout(() => { said.textContent = answer.says; }); // told when it changes, not when it appears
  }
  if (answer?.at != null) {
    // the card that took its place, never its Start: a key held down would press that too
    const to = cards[answer.at] || cards.at(-1) || host.querySelector(".section-title, .zone-clear");
    answer.at = null;
    settled = performance.now();
    if (to) { if (!to.hasAttribute("tabindex")) to.tabIndex = -1; to.focus({ preventScroll: true }); to.scrollIntoView({ block: "nearest" }); }
  } else if (from) {
    const card = cards.find((c) => c.dataset.job === from.id);
    (from.act && card?.querySelector(`[data-act="${from.act}"]`) || card)?.focus({ preventScroll: true });
  }
}

function wireJob(card, { api, apiPost, done }) {
  const id = card.dataset.job;
  const button = (act) => card.querySelector(`[data-act="${act}"]`);
  const full = card.querySelector(".job-full"), error = card.querySelector(".job-error");
  const start = button("start"), more = button("read");
  const show = (p) => {
    reading.set(id, p);
    // as they were written and not as Markdown: what is started is what was seen, all of it
    full.innerHTML = `<p class="meta">What ${marked(p.from)} wrote:</p>
      ${p.note ? `<div class="task-note-words as-written">${linked(p.note)}</div>` : ""}
      ${p.done_when ? `<p class="as-written"><span class="meta">Done when:</span> ${linked(p.done_when)}</p>` : ""}`;
    full.hidden = false;
    if (more) { more.setAttribute("aria-expanded", "true"); more.textContent = "Hide instructions"; }
    if (start) start.textContent = "Start";
  };
  const hide = () => {
    reading.delete(id);
    full.hidden = true;
    full.innerHTML = "";
    more.setAttribute("aria-expanded", "false");
    more.textContent = "Full instructions";
    if (start) start.textContent = "Start…";
  };
  const read = async () => {
    const epoch = vaultEpoch(), p = await api(jobUrl(id));
    return epoch === vaultEpoch() && card.isConnected ? p : null;
  };
  // it opens right over the buttons, which move down past it: the reading begins where the click was
  const open = (p) => { show(p); full.focus({ preventScroll: true }); };
  const act = (name, not, does) => {
    const b = button(name);
    if (b) b.onclick = async () => {
      if (card.getAttribute("aria-busy") === "true" || performance.now() - settled < QUIET) return;
      card.setAttribute("aria-busy", "true");
      error.hidden = true;
      try { await does(); } catch (err) {
        try {
          if (!await stillWaits(api, id)) { await done("That one was already answered somewhere else."); return; }
          if (reading.has(id)) { const now = await read(); if (now && now.digest !== reading.get(id)?.digest) show(now); }
        } catch { /* what went wrong first is what to say */ }
        error.hidden = false;
        error.textContent = `${not} ${err.message}`;
      } finally { card.removeAttribute("aria-busy"); }
    };
  };
  act("read", "Couldn't open them.", async () => {
    if (reading.has(id)) { hide(); return; }
    const p = await read();
    if (p) open(p);
  });
  act("start", "Not started.", async () => {
    let p = reading.get(id);
    if (!p) {
      p = await read();
      // nothing of it is started unseen: what done means counts too
      if (p?.note || p?.done_when) open(p);
      if (!p || reading.has(id)) return;
    }
    const made = await apiPost(`${jobUrl(id)}/start`, { seen: p.digest });
    await done(startedSays(p.agent, made), { given: !wasRefused(made), mine: wasRefused(made) });
  });
  act("change", "Not started.", async () => {
    const p = await read();
    if (!p) return;
    const end = await openGive({ job: p, line: p.what, done_when: p.done_when }, { api, apiPost, to: p.agent_id || "" });
    if (!end) return;
    if (end.gone) await done("That one was already answered somewhere else.");
    else if (end.mine) await done("It's on your list.", { mine: true });
    else await done(startedSays(end.name, end), { given: !wasRefused(end), mine: wasRefused(end) });
  });
  act("dismiss", "Not dismissed.", async () => {
    await apiPost(`/v1/tasks/${encodeURIComponent(id)}/dismiss`, {});
    await done("Dismissed. Nothing was started.");
  });
  if (reading.has(id)) show(reading.get(id));
}

/* ————— the dialog ————— */

const AWAY = { vault: "Its note is in your vault, so it won't be sent.", missing: "Its note isn't on this computer yet, so it won't be sent." };

/// The note of the task being given, under its line: shown whole, and sent unless the tick is taken off.
/// Returns what the route is to be told of it, and {again, close}.
function giveNote(at, id, say) {
  const d = taskDraft(id);
  const away = AWAY[d.note?.state];
  if (away && d.typed === null) {
    at.innerHTML = `<p class="meta">${away}</p>`;
    return { told: async () => false, again() {}, close() {} };
  }
  at.innerHTML = `<label class="give-with"><input type="checkbox" checked> Send its note too</label>
    <p class="meta give-away" hidden></p><div class="give-note" role="region" aria-label="Its note" tabindex="0"></div>`;
  const tick = at.querySelector("input"), box = at.querySelector(".give-note");
  // one added here goes too; one a privacy rule put away as it was saved doesn't
  const noted = () => {
    at.querySelector(".give-with").hidden = d.note?.state !== "here" && d.typed === null;
    at.querySelector(".give-away").hidden = !AWAY[d.note?.state];
    at.querySelector(".give-away").textContent = AWAY[d.note?.state] || "";
  };
  noted();
  const note = taskNote(box, id, { giving: true, say, noted });
  return {
    async told() {
      await d.save(true);
      if (!tick.checked) return false;
      if (d.typed !== null) throw new Error("its note isn't saved yet, so it can't be sent. Save it first, or take the tick off.");
      if (d.note?.state !== "here") return false;
      const { id: its, version, text } = d.note;
      return its ? { id: its, version } : { id: null, version, text }; // the words of an old long task
    },
    again: note.again, close: note.close,
  };
}

/// The note of a suggested task: shown as it was written, until the owner changes it. One that stays in
/// the vault isn't for changing here: what the agent should have goes with the words.
function jobNote(at, job) {
  if (!job.note) { at.innerHTML = ""; return () => undefined; }
  if (job.note_left) {
    at.innerHTML = `<p class="meta">${esc(job.note_left)} Put what it needs in the words above.</p>`;
    return () => undefined;
  }
  at.innerHTML = `<div class="task-note-head"><b>Full instructions</b><button type="button" class="btn btn-quiet job-edit">Edit</button>
      <span class="meta">Written by ${marked(job.from)}, not by you</span></div>
    <div class="give-note" role="region" aria-label="Full instructions" tabindex="0"><div class="task-note-words as-written">${linked(job.note)}</div></div>`;
  at.querySelector(".job-edit").onclick = (e) => {
    const field = document.createElement("textarea");
    Object.assign(field, { className: "task-note-text", maxLength: 12000, value: job.note });
    field.setAttribute("aria-label", "Full instructions");
    at.querySelector(".give-note").replaceWith(field);
    e.target.remove();
    field.focus({ preventScroll: true });
    field.setSelectionRange(0, 0);
  };
  return () => at.querySelector("textarea")?.value;
}

/// The note a proposed memory's task will have: somebody else's words, shown as they were written. Returns
/// what the route is to be told of it, given the note the task got: it is held against what was shown here,
/// and one that went in the vault is answered as not sent.
function proposedNote(at, text, from) {
  at.innerHTML = `<label class="give-with"><input type="checkbox" checked> Send its note too</label>
    <p class="meta">Written by ${marked(from)}, not by you</p>
    <div class="give-note" role="region" aria-label="Its note" tabindex="0"><div class="task-note-words as-written">${linked(text)}</div></div>`;
  const tick = at.querySelector("input");
  return (got) => tick.checked && (got?.id ? { id: got.id, version: got.version, text } : true);
}

/// The dialog. Resolves what the server answered once the to-do was handed over (with the `name` of who
/// has it), else false. A task with no id yet is made by its `make` when the owner gives it, never before:
/// that answers its `id` and the `note` it got, of which `task.note_text` (by `task.from`) is shown first.
/// `task.job`: one somebody suggests; then also {mine} when the owner keeps it, {gone} when it was
/// answered meanwhile.
export async function openGive(task, { api, apiPost, to = "" }) {
  const job = task.job;
  const overlay = document.createElement("div");
  overlay.className = "confirm-overlay";
  overlay.innerHTML = `<div class="confirm-card give-card"><h3>Give this to an agent</h3><p>Loading your agents…</p></div>`;
  document.body.append(overlay);
  return new Promise((resolve) => {
    let release = () => {}, note = null, over = false, given = false, fresh = null; // the task made here, once it is
    const close = (end) => {
      if (over) return;
      over = true;
      note?.close();
      overlay.remove();
      release();
      resolve(end || given);
    };
    release = containDialog(overlay, () => close(), "Give this to an agent");
    overlay.onclick = (e) => { if (e.target === overlay || e.target.closest('a[href^="#"]')) close(); };
    const looked = async () => {
      if (job || !task.id) return null;
      const d = taskDraft(task.id);
      await d.save(true); // what is being written in the list under this goes too
      await d.look();
      return d;
    };
    Promise.all([loadHandoffs(api), looked()]).then(([data, draft]) => {
      if (!overlay.isConnected) return;
      const choices = [{ id: "ask", name: "Let AI Choose the Agent", cannot: data.ask.cannot,
        about: "Ask looks up what the task needs, picks the agent that fits, and briefs it. It takes a minute or so." },
      ...data.agents.map((a) => ({ ...a, about: a.pull
        ? "A connected app: it sees this the next time it looks at its tasks" : [a.role, a.node].filter(Boolean).join(" · ") }))];
      const able = choices.filter((c) => !c.cannot);
      const chosen = able.find((c) => c.id === to) || able.find((c) => c.id === data.last) || able[0];
      const before = words(task, draft?.rest);
      overlay.innerHTML = `<form class="confirm-card give-card"><h3>Give this to an agent</h3>
        ${job ? `<p>Suggested by ${marked(job.from)}. Nothing has started.</p>` : ""}
        <label class="give-label" for="give-words">What to do</label>
        <textarea id="give-words" rows="3" maxlength="4000" required>${esc(before)}</textarea>
        <div class="give-its-note"></div>
        <fieldset><legend class="give-label">Who should do it</legend>
        ${choices.map((c) => `<label class="give-choice${c.cannot ? " off" : ""}">
          <input type="radio" name="give-to" value="${esc(c.id)}" ${c === chosen ? "checked" : ""} ${c.cannot ? "disabled" : ""}>
          <span><b>${esc(c.name)}</b><small>${esc(c.cannot || c.about)}</small></span></label>`).join("")}</fieldset>
        ${data.agents.length ? "" : `<p>You have no agents yet. <a href="#/agents/add">Add one</a></p>`}
        <div class="give-done"><label><span class="give-label">Who says it's done</span>
          <select name="decides"><option value="agent">The agent</option><option value="me">I'll check it</option>
            <option value="file">A file is there</option></select></label>
          <label><span class="give-label" id="give-when-label"></span><input name="when" maxlength="300" autocomplete="off" value="${esc(task.done_when)}"></label></div>
        <p>The agent's own rules still apply, so it may ask for your OK. When it's done the task leaves your Desk; you can reopen it.</p>
        <p class="give-error" role="alert" hidden></p>
        <div class="confirm-actions">${job ? `<button type="button" class="btn btn-quiet give-mine">I'll do it myself</button>` : ""}
          <button type="button" class="btn btn-quiet give-cancel">Cancel</button>
          <button class="btn give-ok" ${chosen ? "" : "disabled"}></button></div></form>`;
      const form = overlay.querySelector("form");
      const its = form.querySelector(".give-its-note"), field = form.querySelector("#give-words");
      const error = form.querySelector(".give-error");
      const say = (text) => { error.hidden = false; error.textContent = text; };
      if (draft) note = giveNote(its, task.id, say);
      const edited = job ? jobNote(its, job) : null;
      const sent = !job && !draft && task.note_text ? proposedNote(its, task.note_text, task.from) : null;
      const ok = form.querySelector(".give-ok");
      const picked = () => choices.find((c) => c.id === form.querySelector('[name="give-to"]:checked')?.value);
      const label = () => { const c = picked(); ok.textContent = !c || c.id === "ask" ? "Let AI Choose the Agent" : `Give to ${c.name}`; };
      label();
      const whenLabel = () => {
        const file = form.elements.decides.value === "file";
        form.querySelector("#give-when-label").textContent = file ? "File it must leave" : "Done when (optional)";
        form.elements.when.required = file;
        form.elements.when.placeholder = file ? "summary.md" : "";
      };
      whenLabel();
      form.onchange = () => { label(); whenLabel(); };
      form.querySelector(".give-cancel").onclick = () => close();
      (form.querySelector('[name="give-to"]:checked') || form.querySelector(".give-cancel")).focus({ preventScroll: true });
      const buttons = [...form.querySelectorAll(".confirm-actions button:not(.give-cancel)")];
      const act = async (button, not, does) => {
        if (buttons.some((b) => b.getAttribute("aria-disabled") === "true")) return;
        buttons.forEach((b) => b.setAttribute("aria-disabled", "true"));
        error.hidden = true;
        try { await does(); } catch (err) {
          if (job && await stillWaits(api, job.id).catch(() => true) === false) { close({ gone: true }); return; }
          say(`${not}: ${err.message}${!fresh ? "" : `${/[.!?”]$/.test(err.message) ? "" : "."} The task is on your list now.`}`);
          if (err.status === 409) note?.again(); // its note as it is now
          button.focus();
        } finally { buttons.forEach((b) => b.removeAttribute("aria-disabled")); }
      };
      const mine = form.querySelector(".give-mine");
      if (mine) mine.onclick = () => act(mine, "Couldn't put it on your list", async () => {
        await apiPost(`/v1/tasks/${encodeURIComponent(job.id)}/take-back`, {});
        close({ mine: true });
      });
      form.onsubmit = (e) => {
        e.preventDefault();
        act(ok, "Couldn't hand it over", async () => {
          const who = picked(), request = field.value, when = form.elements.when.value, decides = form.elements.decides.value;
          let made;
          if (job) {
            // only what was changed is the owner's own words
            const text = edited();
            made = await apiPost(`${jobUrl(job.id)}/start`, { seen: job.digest, to: who.id,
              ...(request !== before && { request }), ...(text !== undefined && text !== job.note && { note: text }),
              ...(when !== (job.done_when || "") && { done_when: when }), ...(decides !== "agent" && { decides }) });
          } else {
            const told = note ? await note.told() : false;
            if (!task.id) { fresh = await task.make(); task.id = fresh.id; }
            made = await apiPost(`/v1/tasks/${encodeURIComponent(task.id)}/give`,
              { to: who.id, request, done_when: when, decides, note: sent ? sent(fresh?.note) : told });
          }
          const end = { ...made, name: who.name };
          if (job || !made?.note_left) { close(end); return; }
          // it went, but not with all that was ticked
          given = end;
          note?.close(); // a proposal's has none of its own to close
          note = null;
          overlay.innerHTML = `<div class="confirm-card give-card"><h3>Handed over</h3><p>${esc(made.note_left)}</p>
            <div class="confirm-actions"><button type="button" class="btn">Close</button></div></div>`;
          const shut = overlay.querySelector("button");
          shut.onclick = () => close();
          shut.focus();
        });
      };
    }, (err) => { if (overlay.isConnected) overlay.querySelector("p").textContent = `Couldn't open this: ${err.message}`; });
  });
}
