// desk.js — the present tense. Tasks (plain / checklist / workout / form
// via templates), goals (intents grown up: decomposed standing queries,
// matches, cascades), and notes (markdown files the user owns). Finished
// things become memories: completing a task or settling a note mints an
// episode — this view is the workshop, the record lives everywhere else.
//
// Lazy-loaded like atlas/pulse; helpers passed in from app.js.

import { decisions, changed, ownFinished, stuckLine, preview, loadError, noteMark, zoneHead } from "/assets/supervision.js";
import { buildNoteEditor, attachMentionTypeahead, taskDraft, taskLine, taskNote, MENTION_RE } from "/assets/notes.js";
import { watchVault } from "/assets/configuration.js";
import { esc, linked } from "/assets/words.js";
import { handOver, openLinks } from "/assets/ember-shell.js";
import {
  drawJobs, EMPTY, groups, handoffControls, loadHandoffs, openGive, otherRow, ownRow, stepsOf, wireHandoffs, workTabs,
} from "/assets/handoff.js";

let api, apiPost, confirmDanger, mdRender;
const ACTOR = "human:dashboard";

// A "list of items" glyph for checklist cards — clicking it opens the
// checklist (rather than completing the task outright).
const LIST_ICON = `<svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5.5 4h8M5.5 8h8M5.5 12h8"/><path d="M2.2 4h.01M2.2 8h.01M2.2 12h.01"/></svg>`;
// a dumbbell for workouts, a clipboard for form tasks — shown on the card's
// completion button in place of the kind label
const WORKOUT_ICON = `<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 8v8M18 8v8M3 10.5v3M21 10.5v3M6 12h12"/></svg>`;
const FORM_ICON = `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="3.5" width="14" height="17" rx="2"/><path d="M9 3.5h6v2.5H9z"/><path d="M8.5 11h7M8.5 15h4"/></svg>`;

// "finished <when>" for a completed card: today / yesterday / "Mon D".
function finishedLabel(iso) {
  const d = (iso || "").slice(0, 10);
  if (!d) return "";
  const today = new Date().toISOString().slice(0, 10);
  const yest = new Date(Date.now() - 86400000).toISOString().slice(0, 10);
  if (d === today) return "today";
  if (d === yest) return "yesterday";
  return new Date(d + "T12:00:00Z").toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/* — celebration: sparks rise from the hearth when something finishes — */
function emberBurst(fromEl) {
  const rect = fromEl.getBoundingClientRect();
  for (let i = 0; i < 14; i++) {
    const spark = document.createElement("span");
    spark.className = "ember-spark";
    spark.style.left = `${rect.x + rect.width / 2}px`;
    spark.style.top = `${rect.y + rect.height / 2}px`;
    spark.style.setProperty("--dx", `${(Math.random() - 0.5) * 90}px`);
    spark.style.setProperty("--dy", `${-40 - Math.random() * 90}px`);
    spark.style.setProperty("--dur", `${650 + Math.random() * 500}ms`);
    spark.style.setProperty("--size", `${2 + Math.random() * 3.5}px`);
    document.body.appendChild(spark);
    setTimeout(() => spark.remove(), 1300);
  }
}

/* — streak from the 14-day completions series: consecutive days with a
   finish, ending today or yesterday (a day off doesn't cool the fire
   until it's two) — */
function streakOf(completions) {
  const days = new Set((completions || []).map(([d]) => d));
  const DAY = 86400000;
  let cursor = Date.now();
  if (!days.has(new Date(cursor).toISOString().slice(0, 10))) cursor -= DAY;
  let streak = 0;
  while (days.has(new Date(cursor).toISOString().slice(0, 10))) {
    streak += 1;
    cursor -= DAY;
  }
  return streak;
}

const TOAST_LINES = [
  "the fire is fed",
  "another log on the hearth",
  "the record grows",
  "warmth earned",
];
export function toast(text) {
  const el = document.createElement("div");
  el.className = "desk-toast";
  el.textContent = text;
  document.body.appendChild(el);
  requestAnimationFrame(() => el.classList.add("in"));
  setTimeout(() => { el.classList.remove("in"); setTimeout(() => el.remove(), 400); }, Math.max(2600, text.length * 80)); // long enough to read
}

/* — a freshly-added task floats in at the top of the list: it grows from
   nothing while fading up, and the cards beneath roll down to make room.
   The next full paint settles it into its real sorted position. — */
function flashNewCard(cardEl) {
  if (!cardEl || !cardEl.animate) return;
  const h = cardEl.offsetHeight;
  if (!h) return;
  cardEl.style.overflow = "hidden";
  const anim = cardEl.animate(
    [
      { height: "0px", opacity: 0, transform: "translateY(-6px)" },
      { height: `${h}px`, opacity: 1, transform: "none" },
    ],
    { duration: 460, easing: "cubic-bezier(.22,.61,.36,1)" },
  );
  anim.onfinish = () => { cardEl.style.overflow = ""; cardEl.style.height = ""; };
}

/* ————— tasks ————— */

const taskUrl = (id) => `/v1/tasks/${encodeURIComponent(id)}`;

// What a list shows of a task. The server says it; a deleted one comes as it was stored.
const lineOf = (t) => t.line ?? preview(t.description, 120);
// Words alone, where the whole line is one link.
const plainLine = (t) => lineOf(t).replace(MENTION_RE, "@$1");

const noteSays = (note) => note ? note.state === "vault" ? "has a note in your vault" : "has a note" : "";
// Where the line itself can hold links, the mark is the button that opens the task. One without a note
// has it too, seen when it is reached for.
const openButton = (t) => `<button type="button" class="note-mark${t.note ? "" : " none"}" aria-expanded="false"
  title="Open" aria-label="Open: ${esc(plainLine(t))}${t.note ? `, ${noteSays(t.note)}` : ""}">${noteMark}</button>`;
function markNote(row, task) {
  const mark = row?.querySelector(".note-mark"), says = noteSays(task.note);
  if (!mark) return;
  mark.classList.toggle("none", !task.note);
  if (mark.tagName === "BUTTON") mark.setAttribute("aria-label", `Open: ${plainLine(task)}${says ? `, ${says}` : ""}`);
  else mark.querySelector(".sr-only").textContent = says ? `, ${says}` : "";
}

/* — a task open where it stands: its note, then what its kind holds — */
const opened = new WeakMap(); // the open element → its task, its note, and how its details are drawn
const rowOf = (at) => at.closest("[data-task], [data-past]");
const expanded = (at, open) => rowOf(at)?.querySelector("[aria-expanded]")?.setAttribute("aria-expanded", String(open));

// `details`: draws the due date, the items and the buttons into the element it is given; none for a
// task that is over. `foot`: what stands under them.
function openTask(at, task, details, foot = "") {
  at.innerHTML = `<div class="task-note"></div>${details ? `<div class="task-rest"></div>` : ""}${foot}`;
  at.hidden = false;
  const it = { task, details };
  opened.set(at, it);
  it.note = taskNote(at.firstElementChild, task.id, { none: task.note === null, say: toast, noted: (note) => {
    it.task.note = note && { state: note.state, id: note.id };
    markNote(rowOf(at), it.task);
  } });
  details?.(at.querySelector(".task-rest"), task);
  expanded(at, true);
}
function closeTask(at) {
  opened.get(at)?.note.close();
  opened.delete(at);
  at.hidden = true;
  at.innerHTML = "";
  expanded(at, false);
}
const toggleTask = (at, task, details) => opened.has(at) ? closeTask(at) : openTask(at, task, details);

// A click on the line opens it, one on a link in it or one that ends a selection doesn't.
function opensOn(row, toggle) {
  row.querySelector(".task-desc").addEventListener("click", (e) => {
    const button = e.target.closest("a, button, input");
    if (button ? button.classList.contains("note-mark") : String(getSelection()) === "") toggle();
  });
}

// The cards' lines: {edit, finish}, and the cards whose line is being edited. Leaving saves them; by then
// the page may have drawn the next one over them, so they are held here and not looked for in it.
const lineEditors = new WeakMap(), beingEdited = new Set();
const unsaved = new Map(); // a line that couldn't be saved on leaving, by its task: back in its box when the list is next drawn
for (const leaving of ["hashchange", "pagehide"]) globalThis.addEventListener?.(leaving, () => {
  for (const card of beingEdited) lineEditors.get(card).finish(true, true);
});

/// A list is about to be drawn again. What is open in it stays: the same elements, with the words being
/// typed, their place and the focus. Returns what puts them back, given the tasks as they are now.
function holdOpen(host) {
  const panels = [...host.querySelectorAll(".task-detail")].filter((p) => opened.has(p));
  const lines = [...host.querySelectorAll(".task-inline-desc")].map((el) => ({ id: rowOf(el).dataset.task,
    value: el.value, at: [el.selectionStart, el.selectionEnd], focus: el === document.activeElement }));
  host.querySelectorAll(".task-inline-desc").forEach((el) => beingEdited.delete(rowOf(el)));
  if (!panels.length && !lines.length) return () => {};
  const ids = panels.map((p) => rowOf(p)?.dataset.task || rowOf(p)?.dataset.past);
  const focus = panels.some((p) => p.contains(document.activeElement)) ? document.activeElement : null;
  const places = panels.flatMap((p) => [...p.querySelectorAll("textarea")].map((el) => [el, el.scrollTop]));
  const row = (id) => id && host.querySelector(`[data-task="${CSS.escape(id)}"], [data-past="${CSS.escape(id)}"]`);
  return (tasks) => {
    panels.forEach((p, i) => {
      const it = opened.get(p), to = row(ids[i]);
      if (!to) { it.note.close(); return; }
      const place = to.querySelector(".task-detail");
      if (place) place.replaceWith(p); else to.append(p);
      expanded(p, true);
      it.task = tasks.find((t) => t.id === ids[i]) || it.task;
      it.note.again();
      // its details are drawn anew unless something is being typed in them
      const rest = p.querySelector(".task-rest");
      const typed = rest && [...rest.querySelectorAll("input:not([type=checkbox])")].some((el) => el === focus || el.value !== el.defaultValue);
      if (rest && !typed) it.details?.(rest, it.task);
    });
    for (const line of lines) lineEditors.get(row(line.id))?.edit(line);
    places.forEach(([el, top]) => { el.scrollTop = top; });
    if (focus?.isConnected) focus.focus({ preventScroll: true });
  };
}

/* — adding one: the line, and the note behind it. What is typed here is kept until it is added, whatever
   page is looked at meanwhile: the last of these drafts is in the form. One before it waits while a
   suggestion of Ask's has the form; while the vault is locked they all are away. — */
let drafts = [], away = [], form = null;
const TASK_LINE_CHARS = 120; // core task_note.rs
const tooLong = (text) => [...text.trim().replace(/(?:\s+#[\w-]+)+$/, "")].length > TASK_LINE_CHARS;
const ITEM = /^\s*(?:[-*+•]|\d{1,3}[.)])\s+/;
const holds = (d) => !!(d?.line.trim() || d?.note.trim());
const sayDraft = () => {
  form.hint.textContent = [tooLong(form.line.value) && "The first sentence becomes the task. The rest goes in its note.",
    drafts.slice(0, -1).some(holds) && "What you were writing comes back once this is added."].filter(Boolean).join(" ");
};
/// The form with the last draft that holds anything. `plain`: in the place of another, whose kind and date go.
function drawDraft(plain = false) {
  drafts = drafts.filter(holds);
  const d = drafts.at(-1) ?? { line: "", note: "" };
  form.line.value = d.line;
  form.note.value = d.note;
  if (d.note) form.showNote(false);
  if (plain) form.plain();
  sayDraft();
}
/// What is in the form is the last draft. Returns it.
function keepDraft() {
  const d = { line: form.line.value, note: form.note.value };
  drafts.splice(Math.max(0, drafts.length - 1), 1, d);
  sayDraft();
  return d;
}
/// A suggestion of Ask's takes the form whole, its line and its note. An earlier one nobody changed goes.
function suggestDraft(line, note) {
  drafts = drafts.filter((d) => !d.suggested);
  drafts.push({ line: String(line ?? ""), note: String(note ?? ""), suggested: true });
  drawDraft();
}
/// It was added as it was `sent`. Its draft goes, on whatever page that is by now, unless more was typed in it.
function draftAdded(sent) {
  for (const list of [drafts, away]) {
    const at = list.findIndex((d) => d.line === sent.line && d.note === sent.note);
    if (at < 0) continue;
    const last = at === list.length - 1;
    list.splice(at, 1);
    if (list === drafts && last) drawDraft(drafts.some(holds)); else sayDraft();
    return;
  }
}
/// `at`: the form of the page being opened, {line, note, hint, showNote(focus), plain()}.
function wireAdding(at) {
  const { line, note, showNote } = form = at;
  watchVault(globalThis.document?.body, ({ locked }) => {
    if (locked) { away.push(...drafts); drafts = []; }
    else { drafts = [...away, ...drafts]; away = []; }
    drawDraft();
  });
  drawDraft();
  for (const field of [line, note]) {
    field.addEventListener("input", keepDraft);
    // a suggestion that was cleared away gives the form back
    field.addEventListener("change", () => { if (drafts.length > 1 && !holds(drafts.at(-1))) drawDraft(true); });
  }
  line.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || !e.shiftKey) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    showNote(true);
  });
  // a field of one line would run pasted lines together: all after the first go in the note
  line.addEventListener("paste", (e) => {
    const text = (e.clipboardData?.getData("text") || "").trim();
    if (!/[\r\n]/.test(text)) return;
    e.preventDefault();
    const [first, ...more] = text.split(/\r\n|\r|\n/);
    const list = ITEM.test(first); // a list has no first line of its own
    line.setRangeText(first.replace(ITEM, "").trim(), line.selectionStart, line.selectionEnd, "end");
    note.value = [note.value.trimEnd(), list ? text : more.join("\n").replace(/^\s*\n/, "")].filter((t) => t.trim()).join("\n\n");
    showNote(false);
    keepDraft();
  });
}
const addedSays = (made) => `Task added.${made.split ? " The rest is in its note." : ""}
  <a href="#/desk/tasks/${encodeURIComponent(made.id)}">Open task</a>`;

function taskPayloadSummary(task) {
  const payload = task.payload || {};
  if (task.kind === "checklist") {
    const items = payload.items || [];
    const done = items.filter((i) => i.done).length;
    return items.length ? `${done} of ${items.length} done` : "";
  }
  if (task.kind === "workout") {
    const n = (payload.exercises || []).length;
    return n ? `${n} exercise${n === 1 ? "" : "s"}` : "";
  }
  return "";
}

// The card meta, minus the kind label (the kind now reads from the button
// icon): recurrence · due/overdue · payload summary. Goal is rendered
// separately so it can carry its own leading separator.
function taskMetaCore(task) {
  const parts = [];
  if (task.frequency && task.frequency !== "one-time") parts.push(esc(task.frequency));
  if (task.remind_at) {
    const d = task.remind_at.slice(0, 10);
    const overdue = task.status === "open" && dueText(d).startsWith("overdue");
    parts.push(overdue
      ? `<span class="task-overdue">overdue — was due ${esc(d)}</span>`
      : `due ${esc(d)}`);
  }
  const summ = taskPayloadSummary(task);
  if (summ) parts.push(esc(summ));
  return parts.join(" · ");
}

function renderExerciseLine(ex) {
  const bits = [ex.category, ex.name];
  if (ex.minutes) bits.push(`${ex.minutes}min`);
  if (ex.zone) bits.push(ex.zone);
  if (ex.distance) bits.push(`${ex.distance}mi`);
  if (ex.reps && ex.weight) bits.push(`${ex.reps}×${ex.weight}lb`);
  if (ex.seconds) bits.push(`${ex.seconds}s`);
  return bits.filter(Boolean).join(" · ");
}

let taskTagFilter = null;
let askedFor = ""; // the one task the address asks for
let workTab = "mine"; // whose to-dos show: mine | agents | own — on the Desk and in All tasks alike
// Draw the switch and make it work; `paint` draws the list again.
function wireTabs(host, paint) {
  host.querySelectorAll("[data-tab]").forEach((b) => {
    b.onclick = async () => {
      workTab = b.dataset.tab;
      await paint();
      host.querySelector(`[data-tab="${workTab}"]`)?.focus();
    };
  });
}
let myShares = [];   // every explicit share — paints the badges
let myFriends = [];  // connected brains — the share picker
async function paintTasks(host, templates, goals, openNoteEditor, opts = {}) {
  let data;
  try { data = await api("/v1/tasks"); }
  catch {
    if (host.querySelectorAll(".editing").length) toast("Couldn't load tasks. What you were writing is still here.");
    else loadError(host, "tasks", () => paintTasks(host, templates, goals, openNoteEditor, opts));
    return;
  }
  const given = await loadHandoffs(api).catch(() => null);
  let sharingFailed = false;
  try { [myShares, myFriends] = await Promise.all([
    api("/v1/sharing").then((d) => d.shares || []),
    // share targets = everyone with an ACTIVE grant (who I share TO) ∪
    // outbound connections — a friend who only connects inbound (the
    // common case: they dial the always-on node) must still be pickable
    Promise.all([
      api("/v1/friends"),
      api("/v1/grants"),
      api("/v1/groups"),
    ]).then(([f, g, gr]) => {
      const targets = new Map();
      // groups first: sharing with the whole group is the common wish
      (gr.groups || []).forEach((x) =>
        targets.set(x.key, { name: x.key, label: `${x.name} (group)` }));
      (f.friends || []).forEach((x) => targets.set(x.name, { name: x.name, entity: x.entity }));
      (g.grants || []).forEach((x) => {
        if (!x.revoked_at && x.friend !== "__default__" && !targets.has(x.friend))
          targets.set(x.friend, { name: x.friend });
      });
      return [...targets.values()];
    }),
  ]); } catch {
    myShares = []; myFriends = []; sharingFailed = true;
  }
  const tasks = data.tasks || [];
  // one that is over, or further down than the list goes, is shown by itself above it
  let alone = null, missed = "";
  const listed = tasks.find((t) => t.id === askedFor);
  if (askedFor && !["open", "backlog"].includes(listed?.status)) {
    try {
      const d = listed ? null : await api(taskUrl(askedFor));
      alone = listed || { ...d.task, line: d.line, note: d.note && { state: d.note.state, id: d.note.id } };
    } catch (err) {
      missed = err.status === 404 ? "That task isn't here any more, or it's in your vault." : `Couldn't open that task: ${err.message}`;
    }
  }
  if (!host.isConnected) return;
  const match = (t) => !taskTagFilter || (t.tags || []).includes(taskTagFilter);
  const open = tasks.filter((t) => t.status === "open" && match(t));
  // A just-added task floats to the top for this render (it grows in;
  // the real sort takes over on the next paint / reload).
  if (opts.flashId) {
    const i = open.findIndex((t) => t.id === opts.flashId);
    if (i > 0) open.unshift(open.splice(i, 1)[0]);
  }
  const backlog = tasks.filter((t) => t.status === "backlog" && match(t));
  const completions = data.completions || [];
  const total14 = completions.reduce((a, [, n]) => a + n, 0);
  const todayISO = new Date().toISOString().slice(0, 10);
  const doneTodayCount = (completions.find(([d]) => d === todayISO) || [])[1] || 0;
  const allTags = [...new Set(tasks.flatMap((t) => t.tags || []))].sort();

  const goalName = (id) => goals.find((g) => g.id === id)?.name;
  const tagChip = (tag) =>
    `<span class="task-tag${tag === "urgent" || tag === "important" ? "" : " plain-tag"}">#${esc(tag)}</span>`;
  const tagged = (task) => `${taskLine(lineOf(task))}${(task.tags || []).map(tagChip).join("")}${openButton(task)}${
    myShares.filter((s) => s.kind === "task" && s.item_id === task.id)
      .map((s) => window.friendAvatar?.(s.friend, {
        entity: myFriends.find((f) => f.name === s.friend)?.entity,
        label: s.label,
        title: `shared with ${s.label || s.friend}${s.collaborate ? " · collaborative" : ""}`,
      }) || "").join("")}`;
  const card = (task) => `
    <div class="card task-card" data-task="${esc(task.id)}" data-kind="${esc(task.kind)}">
      <div class="task-row">
        ${task.kind === "checklist"
          ? `<button class="task-open-btn" title="open the checklist">${LIST_ICON}</button>`
          : task.kind === "workout"
            ? `<button class="task-done-btn has-icon" title="complete workout">${WORKOUT_ICON}</button>`
            : task.kind === "form"
              ? `<button class="task-done-btn has-icon" title="complete form">${FORM_ICON}</button>`
              : `<button class="task-done-btn" title="complete">✓</button>`}
        <div class="task-main">
          <div class="task-desc">${tagged(task)}</div>
          <div class="meta">
            <span class="task-metacore">${taskMetaCore(task)}</span>${
              task.goal_id && goalName(task.goal_id)
                ? `<span class="task-goal" data-sep="${taskMetaCore(task) ? "1" : "0"}">⭑ ${esc(goalName(task.goal_id))}</span>`
                : ""}
          </div>${stepsOf(given?.tasks?.[task.id])}
        </div>
        ${handoffControls(task, given)}
        <button class="task-edit-btn" title="edit the line" aria-label="Edit the line: ${esc(plainLine(task))}">✎</button>
      </div>
      <div class="task-detail" hidden></div>
    </div>`;
  // one that is over: read, and brought back
  const pastCard = (t, attr, lead, says, acts = "") => `
    <div class="card task-card${attr === "done" ? " done-card" : ""}" data-past="${esc(t.id)}" data-${attr}="${esc(t.id)}">
      <div class="task-row">${lead}
        <div class="task-main">
          <div class="task-desc">${taskLine(lineOf(t))}${openButton(t)}</div>
          <div class="meta">${says}</div>
        </div>${acts}
      </div>
      <div class="task-detail" hidden></div>
    </div>`;
  const opensPast = (row, t) => opensOn(row, () => toggleTask(row.querySelector(".task-detail"), t));
  const finishedSays = (t) => `Finished ${esc(finishedLabel(t.completed_at))}`;

  const parts = groups(open, given);
  // a link to one to-do, or one just added, opens the part it is in
  const sought = opts.showId || opts.flashId;
  if (sought) workTab = parts.agents.some((t) => t.id === sought) ? "agents" : "mine";
  const shown = workTab === "own" ? [] : parts[workTab];
  const rows = workTab === "own" ? parts.own.map(ownRow) : workTab === "agents" ? parts.other.map(otherRow) : [];
  const putBack = holdOpen(host);
  const wasOpen = host.querySelector("#task-backlog")?.open;
  const going = alone && ["open", "backlog"].includes(alone.status);
  host.innerHTML = `
    ${missed ? `<p class="meta" role="status">${esc(missed)}</p>` : ""}${!alone ? "" : going ? card(alone)
      : pastCard(alone, "alone", "", alone.status === "done" ? finishedSays(alone) : "Archived",
        `<button class="btn btn-quiet past-back">Bring it back</button>`)}
    ${workTabs(parts, workTab)}
    ${sharingFailed ? `<div class="task-sharing-error"></div>` : ""}
    ${allTags.length ? `<div class="desk-tagbar">
      <button class="loom-chip${!taskTagFilter ? "" : " resting"}" data-tag="">all</button>
      ${allTags.map((t) => `<button class="loom-chip${taskTagFilter === t ? "" : " resting"}"
        data-tag="${esc(t)}">#${esc(t)}</button>`).join("")}</div>` : ""}
    ${shown.map(card).join("")}${rows.length ? `<ul class="summary-list">${rows.join("")}</ul>` : ""}
    ${shown.length || rows.length ? "" : `<p class="meta">${EMPTY[workTab]}</p>`}
    ${backlog.length ? `
      <details class="task-backlog" id="task-backlog"${wasOpen ? " open" : ""}><summary class="meta">${backlog.length} in the backlog</summary>
        ${backlog.map(card).join("")}</details>` : ""}
    <details class="task-backlog task-drawer" id="task-completed"><summary class="meta">completed${
      doneTodayCount ? ` — ${doneTodayCount} today` : ""}</summary>
      <div id="task-completed-list"><div class="meta">…</div></div></details>
    <details class="task-backlog task-drawer" id="task-archive"><summary class="meta">the archive</summary>
      <div id="task-archive-list"><div class="meta">…</div></div></details>
    <details class="task-backlog task-drawer" id="task-deleted"><summary class="meta">recently deleted</summary>
      <div id="task-deleted-list"><div class="meta">…</div></div></details>
    ${total14 ? `<p class="meta" style="margin-top:var(--s3)">${total14} finished in the last two weeks${
      streakOf(completions) >= 2 ? ` · <span class="task-tag">🜂 ${streakOf(completions)}-day streak</span>` : ""}</p>` : ""}`;

  const again = () => paintTasks(host, templates, goals, openNoteEditor);
  const all = alone && !listed ? [alone, ...tasks] : tasks;
  wireHandoffs(host, all, given, { api, apiPost, moved: again });
  wireTabs(host, again);
  const back = host.querySelector(".past-back");
  if (back) {
    opensPast(back.closest(".task-card"), alone);
    back.onclick = async () => {
      back.disabled = true;
      try {
        await (alone.status === "done" ? apiPost(`${taskUrl(alone.id)}/uncomplete`, { actor: ACTOR })
          : apiPost(taskUrl(alone.id), { actor: ACTOR, status: "open" }));
        toast("Back on your list");
        again();
      } catch (err) { back.disabled = false; toast(`Couldn't bring it back: ${err.message}`); }
    };
  }

  // The completed drawer: loaded on open — everything finished today, plus
  // up to 10 more recent, newest first. Un-checking a row reopens the task
  // (it comes back to the desk); the finished date shows on each card.
  if (sharingFailed) loadError(host.querySelector(".task-sharing-error"), "task sharing",
    () => paintTasks(host, templates, goals, openNoteEditor, opts));
  const completedEl = host.querySelector("#task-completed");
  completedEl.addEventListener("toggle", async () => {
    if (!completedEl.open) return;
    const listEl = host.querySelector("#task-completed-list");
    let doneData;
    try { doneData = await api("/v1/tasks?status=done&limit=60"); }
    catch { loadError(listEl, "task history", () => completedEl.dispatchEvent(new Event("toggle"))); return; }
    const done = (doneData.tasks || []).filter(match);
    const todays = done.filter((t) => (t.completed_at || "").slice(0, 10) === todayISO);
    const older = done.filter((t) => (t.completed_at || "").slice(0, 10) !== todayISO).slice(0, 10);
    const shown = todays.concat(older);
    listEl.innerHTML = shown.length ? shown.map((t) => pastCard(t, "done", `
          <input type="checkbox" class="done-restore" checked
            title="uncheck to bring it back to the desk">`, `${esc(t.kind)} · finished ${esc(finishedLabel(t.completed_at))}`)).join("")
      : `<p class="meta" style="color:var(--ink-mute)">nothing finished yet.</p>`;
    listEl.querySelectorAll(".done-card").forEach((cardEl) => {
      const id = cardEl.dataset.done;
      opensPast(cardEl, shown.find((t) => t.id === id));
      cardEl.querySelector(".done-restore").onchange = async (e) => {
        if (e.target.checked) return; // only un-checking brings it back
        await apiPost(`/v1/tasks/${id}/uncomplete`, { actor: ACTOR });
        toast("back on the desk");
        paintTasks(host, templates, goals, openNoteEditor);
      };
    });
  });

  // The archive drawer: loaded on open; restore brings a task back to
  // the desk, delete-forever purges the row (its completed history, if
  // any, already lives in the record as episodes and stays).
  const archiveEl = host.querySelector("#task-archive");
  archiveEl.addEventListener("toggle", async () => {
    if (!archiveEl.open) return;
    const listEl = host.querySelector("#task-archive-list");
    let data;
    try { data = await api("/v1/tasks?status=archived"); }
    catch { loadError(listEl, "task history", () => archiveEl.dispatchEvent(new Event("toggle"))); return; }
    const archived = data.tasks || [];
    listEl.innerHTML = archived.length ? archived.map((t) => pastCard(t, "arch", "", `${esc(t.kind)} · archived`, `
          <button class="btn btn-quiet arch-restore">restore</button>
          <button class="btn btn-quiet arch-purge">delete forever</button>`)).join("")
      : `<p class="meta" style="color:var(--ink-mute)">nothing archived.</p>`;
    listEl.querySelectorAll(".task-card").forEach((cardEl) => {
      const id = cardEl.dataset.arch;
      opensPast(cardEl, archived.find((t) => t.id === id));
      cardEl.querySelector(".arch-restore").onclick = async () => {
        await apiPost(`/v1/tasks/${id}`, { actor: ACTOR, status: "open" });
        paintTasks(host, templates, goals, openNoteEditor);
      };
      cardEl.querySelector(".arch-purge").onclick = async () => {
        if (!(await confirmDanger({
          title: "Delete this task forever?",
          body: "The task row is permanently removed. Any completions it minted are episodes — those stay in the record.",
          action: "delete forever",
        }))) return;
        await fetch(`/v1/tasks/${id}?actor=${encodeURIComponent(ACTOR)}`, { method: "DELETE" });
        cardEl.remove();
      };
    });
  });

  // The recently-deleted drawer (v43 op_journal): hard-deleted tasks are
  // recoverable from their journaled post-image — restore re-inserts the
  // full row and journals the restore itself.
  const deletedEl = host.querySelector("#task-deleted");
  deletedEl.addEventListener("toggle", async () => {
    if (!deletedEl.open) return;
    const listEl = host.querySelector("#task-deleted-list");
    let data;
    try { data = await api("/v1/tasks/deleted"); }
    catch { loadError(listEl, "task history", () => deletedEl.dispatchEvent(new Event("toggle"))); return; }
    const rows = data.tasks || data.deleted || [];
    listEl.innerHTML = rows.length ? rows.map((t) => `
      <div class="card task-card" data-del="${esc(t.id)}" style="opacity:.6">
        <div class="task-row">
          <div class="task-main">
            <div class="task-desc">${taskLine(lineOf(t) || "(untitled)")}</div>
            <div class="meta">deleted ${esc((t.deleted_at || "").slice(0, 16).replace("T", " "))}</div>
          </div>
          <button class="btn btn-quiet del-restore">restore</button>
        </div>
      </div>`).join("")
      : `<p class="meta" style="color:var(--ink-mute)">nothing deleted recently.</p>`;
    listEl.querySelectorAll(".task-card").forEach((cardEl) => {
      cardEl.querySelector(".del-restore").onclick = async () => {
        await apiPost(`/v1/tasks/${cardEl.dataset.del}/restore`, { actor: ACTOR });
        toast("restored from the journal");
        paintTasks(host, templates, goals, openNoteEditor);
      };
    });
  });

  host.querySelectorAll(".desk-tagbar .loom-chip").forEach((chip) => {
    chip.onclick = () => {
      taskTagFilter = chip.dataset.tag || null;
      paintTasks(host, templates, goals, openNoteEditor);
    };
  });
  host.querySelectorAll(".task-card[data-task]").forEach((cardEl) => {
    const id = cardEl.dataset.task;
    const task = all.find((t) => t.id === id);

    const descBox = cardEl.querySelector(".task-desc");
    const refresh = () => paintTasks(host, templates, goals, openNoteEditor);

    // The ✓ button (non-checklist kinds) completes the task outright.
    const doneBtn = cardEl.querySelector(".task-done-btn");
    if (doneBtn) doneBtn.onclick = async (e) => {
      // Workouts and forms want their payload finalized in the detail
      // panel; completing from the ✓ sends whatever is currently saved.
      const before = streakOf(completions);
      emberBurst(e.currentTarget);
      const result = await apiPost(`/v1/tasks/${id}/complete`, { actor: ACTOR });
      const doneToday = (completions.find(([d]) => d === new Date().toISOString().slice(0, 10))?.[1] || 0) + 1;
      const line = TOAST_LINES[Math.floor(doneToday % TOAST_LINES.length)];
      const streak = Math.max(before, streakOf(completions.concat([[new Date().toISOString().slice(0, 10), 1]])));
      toast(streak >= 2 ? `${line} — day ${streak} of the streak` : `${line} — ${doneToday} today`);
      if (result.note_prefill) {
        openNoteEditor(null, result.note_prefill);
      }
      paintTasks(host, templates, goals, openNoteEditor);
    };

    const details = (at, t) => paintTaskDetail(at, t, templates, refresh);
    const toggle = () => toggleTask(cardEl.querySelector(".task-detail"), task, details);
    opensOn(cardEl, toggle);
    // Checklist cards lead with a list icon that opens the checklist
    // (view/check/add items, then "Complete Task" from inside).
    const openBtn = cardEl.querySelector(".task-open-btn");
    if (openBtn) openBtn.onclick = toggle;

    // The ✎ edit icon: edit the line IN PLACE and open the task for its note,
    // what its kind holds and the due date. Again, or Enter, saves the line;
    // Escape leaves it as it was.
    const pencil = cardEl.querySelector(".task-edit-btn");
    // Hashtags are stored split-out (server re-extracts on save), so show
    // them inline in the editable text — item 10.
    const before = [task.line ?? task.description, ...(task.tags || []).map((t) => `#${t}`)].join(" ").trim();
    const stop = () => {
      beingEdited.delete(cardEl);
      cardEl.classList.remove("editing");
      descBox.innerHTML = tagged(task);
      expanded(descBox, opened.has(cardEl.querySelector(".task-detail")));
    };
    let saving = false;
    const finish = async (save, left) => {
      const inp = descBox.querySelector(".task-inline-desc"), text = inp?.value.trim();
      if (!inp || saving) return;
      if (!save || !text || text === before) { stop(); return; }
      saving = true;
      try {
        if (!left) await taskDraft(id).save(); // the end of a long line goes after what the note says
        const said = await apiPost(taskUrl(id), { actor: ACTOR, description: text }, { keepalive: true });
        if (said?.split) toast("Saved. The rest is in its note.");
      } catch (err) {
        toast(`Couldn't save the task: ${err.message}`);
        if (!cardEl.isConnected) { unsaved.set(id, text); beingEdited.delete(cardEl); }
        return;
      } finally { saving = false; }
      stop();
      if (!cardEl.isConnected) return;
      refresh();
    };
    const edit = ({ value = before, at = [value.length, value.length], focus = true } = {}) => {
      beingEdited.add(cardEl);
      cardEl.classList.add("editing");
      descBox.innerHTML =
        `<input class="task-inline-desc" value="${esc(value)}" title="edit — Enter saves" aria-label="The task's line" style="width:100%">`;
      const inp = descBox.querySelector(".task-inline-desc");
      attachMentionTypeahead(inp);
      attachHashtagTypeahead(inp, allTags);
      inp.setSelectionRange(...at);
      if (focus) inp.focus({ preventScroll: true });
      inp.addEventListener("keydown", (e) => {
        if (e.key === "Enter") finish(true);
        if (e.key === "Escape") { stop(); pencil.focus({ preventScroll: true }); }
      });
    };
    lineEditors.set(cardEl, { edit, finish });
    pencil.onclick = () => {
      const at = cardEl.querySelector(".task-detail");
      if (descBox.querySelector(".task-inline-desc")) { finish(true); if (opened.has(at)) closeTask(at); return; }
      if (!opened.has(at)) openTask(at, task, details);
      edit();
    };
  });
  putBack(all);
  for (const [id, value] of unsaved) {
    const line = lineEditors.get(host.querySelector(`.task-card[data-task="${CSS.escape(id)}"]`));
    if (line) { unsaved.delete(id); line.edit({ value, focus: false }); }
  }

  if (opts.flashId) {
    flashNewCard(host.querySelector(`.task-card[data-task="${opts.flashId}"]`));
  }
}

// Hashtag typeahead for task descriptions (item 10): local completion from
// the tags already in use. Mirrors attachMentionTypeahead's shape but needs
// no API — tags are a known, small set. Inserts `#tag `.
export function attachHashtagTypeahead(fieldEl, tags) {
  const pop = document.createElement("div");
  pop.className = "ne-mention-pop ne-pop-under";
  pop.hidden = true;
  const parent = fieldEl.parentElement;
  if (getComputedStyle(parent).position === "static") parent.style.position = "relative";
  fieldEl.insertAdjacentElement("afterend", pop);
  let hashAt = -1;
  const hide = () => { pop.hidden = true; hashAt = -1; };
  fieldEl.addEventListener("input", () => {
    const caret = fieldEl.selectionStart;
    const before = fieldEl.value.slice(0, caret);
    const at = before.lastIndexOf("#");
    if (at < 0 || (at > 0 && /\S/.test(before[at - 1]) && before[at - 1] !== "#")) { hide(); return; }
    const q = before.slice(at + 1).toLowerCase();
    if (/[\s#]/.test(q)) { hide(); return; }
    const hits = (tags || []).filter((t) => t.toLowerCase().startsWith(q)).slice(0, 6);
    if (!hits.length) { hide(); return; }
    hashAt = at;
    pop.innerHTML = hits.map((t) => `<button class="ne-mention-opt" data-tag="${esc(t)}">#${esc(t)}</button>`).join("");
    pop.hidden = false;
    pop.querySelectorAll(".ne-mention-opt").forEach((opt) => {
      opt.onclick = () => {
        const caretNow = fieldEl.selectionStart;
        fieldEl.value = fieldEl.value.slice(0, hashAt) + `#${opt.dataset.tag} ` + fieldEl.value.slice(caretNow);
        hide();
        fieldEl.focus();
      };
    });
  });
  fieldEl.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !pop.hidden) { e.stopImmediatePropagation(); hide(); }
    if (e.key === "Enter" && !pop.hidden) {
      const first = pop.querySelector(".ne-mention-opt");
      if (first) { e.preventDefault(); e.stopImmediatePropagation(); first.click(); }
    }
  });
  return hide;
}

// Turn a pasted chunk of text into checklist items: one per line,
// trimmed, with a leading list marker stripped (bullets - * • · – — +,
// numbers "1." / "1)" / "(1)", and a markdown checkbox "[ ]" / "[x]").
// Blank lines and marker-only lines drop out.
function splitChecklistText(text) {
  return String(text || "")
    .split(/\r\n|[\r\n\u2028\u2029]/)
    .map((line) => line
      .trim()
      .replace(/^\s*(?:[-*•·–—+]|\d+[.)]|\(\d+\))\s+/, "")
      .replace(/^\[[ xX]?\]\s*/, "")
      .trim())
    .filter(Boolean);
}

function paintTaskDetail(detail, task, templates, refresh) {
  const payload = task.payload || {};
  let inner = "";
  if (task.kind === "checklist") {
    const items = payload.items || [];
    inner = `
      ${items.map((item, i) => `
        <label class="check-item${item.done ? " done" : ""}"><input type="checkbox" data-i="${i}" ${item.done ? "checked" : ""}>
          <span>${linked(item.text)}</span>
          <button class="linkish check-edit" data-i="${i}" title="edit this item">✎</button>
          <button class="linkish check-del" data-i="${i}" title="delete this item">×</button></label>`).join("")}
      <div class="searchbar" style="margin-top:var(--s2)">
        <input class="check-new" placeholder="add an item… (or paste a list)">
      </div>`;
  } else if (task.kind === "workout") {
    const exercises = payload.exercises || [];
    inner = `
      ${exercises.map((ex, i) => `
        <div class="exercise-line"><span>${esc(renderExerciseLine(ex))}</span>
          <button class="linkish ex-rm" data-i="${i}">×</button></div>`).join("")}
      <div class="exercise-add">
        <select class="ex-cat">
          <option value="strength">strength</option>
          <option value="cardio">cardio</option>
          <option value="flexibility">flexibility</option>
        </select>
        <input class="ex-name" placeholder="exercise…" style="flex:1"
          list="ex-suggest-${esc(task.id)}" autocomplete="off">
        <datalist id="ex-suggest-${esc(task.id)}"></datalist>
        <input class="ex-a" type="number" placeholder="reps" style="width:70px">
        <input class="ex-b" type="number" placeholder="lb" style="width:70px">
        <select class="ex-zone" hidden>
          <option value="">zone…</option>
          ${["zone1", "zone2", "zone3", "zone4", "zone5", "vo2max"]
            .map((z) => `<option>${z}</option>`).join("")}
        </select>
        <input class="ex-dist" type="number" step="0.1" placeholder="mi" style="width:70px" hidden>
        <select class="ex-sets" title="log this as N sets">
          ${[1, 2, 3, 4, 5].map((n) => `<option value="${n}">×${n}</option>`).join("")}
        </select>
        <button class="btn ex-add">add</button>
      </div>`;
  } else if (task.kind === "form") {
    const template = templates.find((t) => t.id === task.template_id);
    const values = payload.values || {};
    const fields = (template?.fields || []);
    inner = fields.map((f) => `
      <label class="form-field">${esc(f.label || f.key)}
        ${f.type === "checkbox"
          ? `<input type="checkbox" data-key="${esc(f.key)}" ${values[f.key] ? "checked" : ""}>`
          : f.type === "select"
            ? `<select data-key="${esc(f.key)}">${(f.options || []).map((o) =>
                `<option ${values[f.key] === o ? "selected" : ""}>${esc(o)}</option>`).join("")}</select>`
            : `<input type="${f.type === "number" ? "number" : "text"}"
                 data-key="${esc(f.key)}" value="${esc(values[f.key] ?? "")}">`}
      </label>`).join("");
  }
  detail.innerHTML = `
    <div class="task-due-row" style="display:flex; gap:var(--s2); align-items:center; margin-bottom:var(--s2); flex-wrap:wrap">
      <label class="meta">due <input class="task-edit-due" type="date"
        value="${esc((task.remind_at || "").slice(0, 10))}" title="due date — clear it to remove"></label>
      <button class="btn btn-quiet task-due-quick" data-days="1">tomorrow</button>
      <button class="btn btn-quiet task-due-quick" data-days="7">next week</button>
    </div>
    ${inner}
    ${myFriends.length ? `
    <div class="searchbar task-share-row" style="margin-top:var(--s2); flex-wrap:wrap; align-items:center">
      <span class="meta">share:</span>
      <select class="task-share-friend">
        <option value="">(choose who)</option>
        ${myFriends.map((f) => `<option value="${esc(f.name)}">${esc(f.label || f.name)}</option>`).join("")}
      </select>
      ${task.kind === "checklist"
        ? `<label class="meta"><input type="checkbox" class="task-share-collab"> they can tick items</label>` : ""}
      <button class="btn btn-quiet task-share-btn">share</button>
      ${myShares.filter((s) => s.kind === "task" && s.item_id === task.id).map((s) =>
        `<span class="task-tag plain-tag">${esc(s.label || s.friend)}${s.collaborate ? " ✎" : ""}
          <button class="linkish task-unshare" data-friend="${esc(s.friend)}" title="un-share">×</button></span>`).join("")}
    </div>` : ""}
    <div class="tend-actions" style="margin-top:var(--s3)">
      ${task.kind === "checklist"
        ? `<button class="btn task-complete-btn" title="finish this checklist">Complete Task</button>` : ""}
      <button class="btn task-backlog-btn">${task.status === "backlog" ? "back to open" : "to backlog"}</button>
      <button class="btn task-del" title="off the desk, restorable from the archive">archive</button>
    </div>`;

  // — sharing (v46): pin this task to a connected brain / un-pin.
  // Updates land IN PLACE: the local share cache mutates, the detail
  // re-renders (staying open), and the card's badges redraw — no full
  // repaint, so the user never loses their spot.
  const redrawShares = () => {
    const card = detail.closest(".task-card");
    card?.querySelectorAll(".task-desc .fravatar, .task-desc .fravatar-group").forEach((a) => a.remove());
    const chips = myShares
      .filter((s) => s.kind === "task" && s.item_id === task.id)
      .map((s) => window.friendAvatar?.(s.friend, {
        entity: myFriends.find((f) => f.name === s.friend)?.entity,
        label: s.label,
        title: `shared with ${s.label || s.friend}${s.collaborate ? " · collaborative" : ""}`,
      }) || "").join("");
    card?.querySelector(".task-desc")?.insertAdjacentHTML("beforeend", chips);
    paintTaskDetail(detail, task, templates, refresh);
  };
  detail.querySelector(".task-share-btn")?.addEventListener("click", async () => {
    const friend = detail.querySelector(".task-share-friend")?.value;
    if (!friend) return;
    const collaborate = detail.querySelector(".task-share-collab")?.checked || false;
    const res = await apiPost("/v1/sharing", {
      actor: ACTOR, action: "share", kind: "task", item_id: task.id, friend, collaborate,
    }).catch((err) => { toast(`Couldn't share task: ${err.message}`); return null; });
    if (!res) return;
    myShares = myShares.filter((s) => !(s.kind === "task" && s.item_id === task.id && s.friend === friend));
    myShares.push({ kind: "task", item_id: task.id, friend, collaborate,
      label: myFriends.find((f) => f.name === friend)?.label || friend });
    redrawShares();
  });
  detail.querySelectorAll(".task-unshare").forEach((btn) => {
    btn.onclick = async () => {
      const friend = btn.dataset.friend;
      try {
        await apiPost("/v1/sharing", {
          actor: ACTOR, action: "unshare", kind: "task", item_id: task.id, friend,
        });
      } catch (err) { toast(`Couldn't stop sharing: ${err.message}`); return; }
      myShares = myShares.filter((s) => !(s.kind === "task" && s.item_id === task.id && s.friend === friend));
      redrawShares();
    };
  });

  // Description is edited in place on the card (via the ✎ button), not here.
  const dueEl = detail.querySelector(".task-edit-due");
  const saveDue = async (val) => {
    await apiPost(`/v1/tasks/${task.id}`, {
      actor: ACTOR,
      remind_at: val ? `${val}T12:00:00Z` : null,
    });
    refresh();
  };
  dueEl.addEventListener("change", () => saveDue(dueEl.value));
  detail.querySelectorAll(".task-due-quick").forEach((b) => {
    b.onclick = () => {
      const d = new Date();
      d.setDate(d.getDate() + Number(b.dataset.days));
      saveDue(d.toISOString().slice(0, 10));
    };
  });

  const savePayload = async (next) => {
    await apiPost(`/v1/tasks/${task.id}`, { actor: ACTOR, payload: next });
    task.payload = next;
  };
  if (task.kind === "checklist") {
    // Keep the card's "x of y done" count live while the detail is open,
    // so checking or deleting an item updates it without a full repaint.
    const syncCardSummary = () => {
      const metaEl = detail.closest(".task-card")?.querySelector(".meta");
      if (!metaEl) return;
      const core = taskMetaCore(task);
      const mc = metaEl.querySelector(".task-metacore");
      if (mc) mc.innerHTML = core;
      const ge = metaEl.querySelector(".task-goal");
      if (ge) ge.dataset.sep = core ? "1" : "0";
    };
    detail.querySelectorAll(".check-item input").forEach((box) => {
      box.onchange = async () => {
        box.closest(".check-item")?.classList.toggle("done", box.checked);
        const items = (task.payload?.items || []).slice();
        items[+box.dataset.i] = { ...items[+box.dataset.i], done: box.checked };
        await savePayload({ ...task.payload, items });
        syncCardSummary();
      };
    });
    // ✎ on an item: swap the text for an inline editor. Enter or blur
    // saves (a blank edit is a no-op — deletion stays an explicit ×),
    // Escape cancels. The editor lives inside the <label>, so clicks
    // must not toggle the checkbox.
    detail.querySelectorAll(".check-edit").forEach((btn) => {
      btn.onclick = (e) => {
        e.preventDefault();
        e.stopPropagation();
        const i = +btn.dataset.i;
        const row = btn.closest(".check-item");
        const span = row?.querySelector("span");
        if (!span || row.querySelector(".check-edit-input")) return;
        const current = (task.payload?.items || [])[i]?.text ?? "";
        const input = document.createElement("input");
        input.className = "check-edit-input";
        input.value = current;
        span.replaceWith(input);
        input.focus();
        input.setSelectionRange(current.length, current.length);
        let settled = false;
        const finish = async (save) => {
          if (settled) return;
          settled = true;
          const text = input.value.trim();
          if (save && text && text !== current) {
            const items = (task.payload?.items || []).slice();
            items[i] = { ...items[i], text };
            await savePayload({ ...task.payload, items });
          }
          paintTaskDetail(detail, task, [], refresh);
        };
        input.addEventListener("keydown", (ev) => {
          if (ev.key === "Enter") { ev.preventDefault(); finish(true); }
          else if (ev.key === "Escape") { ev.preventDefault(); finish(false); }
        });
        input.addEventListener("blur", () => finish(true));
        input.addEventListener("click", (ev) => { ev.preventDefault(); ev.stopPropagation(); });
      };
    });
    // × on an item: confirm with a modal, then remove it and re-render.
    detail.querySelectorAll(".check-del").forEach((btn) => {
      btn.onclick = async (e) => {
        e.preventDefault();  // it lives inside the <label> — don't toggle the box
        e.stopPropagation();
        const i = +btn.dataset.i;
        const item = (task.payload?.items || [])[i];
        if (!(await confirmDanger({
          title: "Delete this item?",
          body: `“${item?.text ?? ""}” will be removed from the checklist.`,
          action: "delete",
        }))) return;
        const items = (task.payload?.items || []).slice();
        items.splice(i, 1);
        await savePayload({ ...task.payload, items });
        syncCardSummary();
        paintTaskDetail(detail, task, [], refresh);
      };
    });
    const newItem = detail.querySelector(".check-new");
    const addItems = async (texts) => {
      const fresh = texts.map((t) => ({ text: t, done: false }));
      const items = (task.payload?.items || []).concat(fresh);
      await savePayload({ ...(task.payload || {}), items });
      syncCardSummary();
      paintTaskDetail(detail, task, [], refresh);
      // re-render replaced the input — refocus it so the next item can be
      // typed straight away
      detail.querySelector(".check-new")?.focus();
    };
    // add-one-at-a-time (unchanged): type an item, press Enter
    newItem.addEventListener("keydown", async (e) => {
      if (e.key !== "Enter" || !newItem.value.trim()) return;
      await addItems([newItem.value.trim()]);
    });
    // paste a chunk: a multi-line paste is split into one item per line
    // (single-line pastes fall through to the normal add-one flow)
    newItem.addEventListener("paste", async (e) => {
      const text = (e.clipboardData || window.clipboardData)?.getData("text") || "";
      if (!/[\r\n\u2028\u2029]/.test(text)) return; // one line — let the input handle it
      e.preventDefault();
      const parsed = splitChecklistText(text);
      if (parsed.length) await addItems(parsed);
    });
  }
  if (task.kind === "workout") {
    const cat = detail.querySelector(".ex-cat");
    const nameEl = detail.querySelector(".ex-name");
    const suggest = detail.querySelector("datalist");
    const a = detail.querySelector(".ex-a");
    const b = detail.querySelector(".ex-b");
    // the logger remembers: recent exercises for this category suggest
    // themselves, and picking one prefills last time's numbers
    const paintSuggestions = () => {
      suggest.innerHTML = recentExercises
        .filter((ex) => ex.category === cat.value)
        .map((ex) => `<option value="${esc(ex.name)}">`).join("");
    };
    nameEl.addEventListener("input", () => {
      const hit = recentExercises.find((ex) =>
        ex.category === cat.value &&
        ex.name.toLowerCase() === nameEl.value.trim().toLowerCase());
      if (!hit) return;
      if (cat.value === "strength") {
        if (hit.reps && !a.value) a.value = hit.reps;
        if (hit.weight && !b.value) b.value = hit.weight;
      } else if (cat.value === "cardio") {
        if (hit.minutes && !a.value) a.value = Math.round(hit.minutes);
        if (hit.zone && !b.value) b.value = String(hit.zone).replace(/\D/g, "");
      } else if (hit.seconds && !a.value) {
        a.value = hit.seconds;
      }
    });
    const zoneEl = detail.querySelector(".ex-zone");
    const distEl = detail.querySelector(".ex-dist");
    const setsEl = detail.querySelector(".ex-sets");
    const relabel = () => {
      const mode = cat.value;
      a.placeholder = mode === "strength" ? "reps" : mode === "cardio" ? "min" : "sec";
      b.style.display = mode === "strength" ? "" : "none";
      zoneEl.hidden = mode !== "cardio";
      distEl.hidden = mode !== "cardio";
      setsEl.hidden = mode !== "strength";
    };
    cat.onchange = () => { relabel(); paintSuggestions(); };
    relabel();
    paintSuggestions();
    detail.querySelector(".ex-add").onclick = async () => {
      const name = detail.querySelector(".ex-name").value.trim();
      if (!name) return;
      const ex = { category: cat.value, name };
      let copies = 1;
      if (cat.value === "strength") {
        ex.reps = +a.value || 0;
        ex.weight = +b.value || 0;
        copies = +setsEl.value || 1; // each set is its own line, codi-style
      } else if (cat.value === "cardio") {
        ex.minutes = +a.value || 0;
        if (zoneEl.value) ex.zone = zoneEl.value;
        if (distEl.value) ex.distance = +distEl.value;
      } else {
        ex.seconds = +a.value || 0;
      }
      const exercises = (task.payload?.exercises || [])
        .concat(Array.from({ length: copies }, () => ({ ...ex })));
      await savePayload({ ...(task.payload || {}), exercises });
      paintTaskDetail(detail, task, [], refresh);
    };
    detail.querySelectorAll(".ex-rm").forEach((rm) => {
      rm.onclick = async () => {
        const exercises = (task.payload?.exercises || []).slice();
        exercises.splice(+rm.dataset.i, 1);
        await savePayload({ ...(task.payload || {}), exercises });
        paintTaskDetail(detail, task, [], refresh);
      };
    });
  }
  if (task.kind === "form") {
    detail.querySelectorAll("[data-key]").forEach((field) => {
      field.onchange = async () => {
        const values = { ...(task.payload?.values || {}) };
        values[field.dataset.key] =
          field.type === "checkbox" ? field.checked : field.value;
        await savePayload({ ...(task.payload || {}), values });
      };
    });
  }
  // Complete Task (checklist): finish the whole checklist, but warn first
  // if items are still unchecked — a chance to review before closing it out.
  detail.querySelector(".task-complete-btn")?.addEventListener("click", async () => {
    const items = task.payload?.items || [];
    const left = items.filter((i) => !i.done).length;
    if (left > 0 && !(await confirmDanger({
      title: "Complete this task?",
      body: `${left} of ${items.length} item${items.length === 1 ? "" : "s"} ${
        left === 1 ? "is" : "are"} still unchecked. Complete the task anyway, or review it first?`,
      action: "complete anyway",
    }))) return;
    await apiPost(`/v1/tasks/${task.id}/complete`, { actor: ACTOR });
    toast("the fire is fed");
    refresh();
  });
  detail.querySelector(".task-backlog-btn").onclick = async () => {
    await apiPost(`/v1/tasks/${task.id}`, {
      actor: ACTOR,
      status: task.status === "backlog" ? "open" : "backlog",
    });
    refresh();
  };
  // Archiving is reversible (the archive drawer restores) — no modal.
  detail.querySelector(".task-del").onclick = async () => {
    await apiPost(`/v1/tasks/${task.id}`, { actor: ACTOR, status: "archived" });
    refresh();
  };
}

/* ————— goals ————— */

/* — Projects rail: declared projects, each a container of repos. A
   project is an ENTITY; clicking it opens its card (compose repos,
   tasks/notes mentioning it). Distinct from goals — a container, not
   an aim. — */
async function paintProjects(host) {
  if (!host) return;
  // the person modal (app.js) composes/detaches repos on project cards —
  // let it repaint this rail so the Desk reflects the edit immediately
  window.__refreshDeskProjects = () => {
    if (document.body.contains(host)) paintProjects(host);
  };
  let projects;
  try { ({ projects } = await api("/v1/projects")); }
  catch { loadError(host, "projects", () => paintProjects(host)); return; }
  host.innerHTML = `
    <h2 class="section-title">projects <span class="meta" style="font-weight:400">— containers of work; @-mentionable in tasks &amp; notes</span></h2>
    ${(projects || []).map((p) => `
      <div class="card task-card project-card" data-project="${esc(p.name)}" data-project-id="${esc(p.id)}">
        <div class="task-row" style="align-items:baseline">
          <button class="linkish project-open">◈ ${esc(p.name)}</button>
          <button class="task-edit-btn project-rename" title="rename this project — everything pointing at it follows (by entity id)">✎</button>
          ${p.repos.length ? `<span class="statchip" title="GitHub repos included in this project">${p.repos.length} repo${p.repos.length === 1 ? "" : "s"}</span>` : ""}
          ${p.evidence ? `<span class="meta">${p.evidence} episodes${p.last_activity ? ` · ${esc(p.last_activity)}` : ""}</span>` : ""}
        </div>
        <div class="searchbar project-rename-row" hidden>
          <input class="project-rename-input" value="${esc(p.name)}" style="flex:1">
          <button class="btn project-rename-save">rename</button>
        </div>
        ${p.repos.length ? `<div class="meta">${p.repos.map((r) => esc(r[1])).join(" · ")}</div>` : ""}
      </div>`).join("") || `<p class="meta" style="color:var(--ink-mute)">no projects yet — declare one to include GitHub repos and work under it.</p>`}
    <div class="searchbar" style="margin-top:var(--s3)">
      <input id="project-name" placeholder="declare a project…">
      <button class="btn" id="project-add">create</button>
    </div>`;
  host.querySelectorAll(".project-card").forEach((card) => {
    // open by entity id — the name can case-collide with a same-named
    // repo, which would resolve the modal to the wrong entity. The whole
    // card is the target: repo-bearing cards are mostly metadata, and a
    // click there landing nowhere reads as "the modal doesn't open".
    card.style.cursor = "pointer";
    card.onclick = () => window.__openPersonModal?.(card.dataset.projectId || card.dataset.project);
    // ✎ rename in place (item 12): by ENTITY ID, so tasks/notes/edges/
    // goals follow automatically and a same-named Org/Person is never
    // collapsed in (the server refuses a taken name — merge covers that).
    const row = card.querySelector(".project-rename-row");
    const input = card.querySelector(".project-rename-input");
    card.querySelector(".project-rename").onclick = (e) => {
      e.stopPropagation();
      row.hidden = !row.hidden;
      if (!row.hidden) { input.focus(); input.select(); }
    };
    row.onclick = (e) => e.stopPropagation();
    const save = async () => {
      const name = input.value.trim();
      if (!name || name === card.dataset.project) { row.hidden = true; return; }
      try {
        await apiPost("/v1/entities/rename", { actor: ACTOR, id: card.dataset.projectId, name });
        paintProjects(host);
      } catch (err) {
        input.value = card.dataset.project;
        row.hidden = true;
        toast(`✗ ${err.message}`);
      }
    };
    card.querySelector(".project-rename-save").onclick = (e) => { e.stopPropagation(); save(); };
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") save();
      if (e.key === "Escape") { row.hidden = true; input.value = card.dataset.project; }
    });
  });
  const add = async () => {
    const name = host.querySelector("#project-name").value.trim();
    if (!name) return;
    try {
      const res = await apiPost("/v1/projects", { actor: ACTOR, name });
      window.__openPersonModal?.(res?.id || name);
      paintProjects(host);
    } catch (err) { toast(`Couldn't create project: ${err.message}`); }
  };
  host.querySelector("#project-add").onclick = add;
  host.querySelector("#project-name").addEventListener("keydown", (e) => {
    if (e.key === "Enter") add();
  });
}

async function paintGoals(host) {
  let data;
  try { data = await api("/v1/intents"); }
  catch { loadError(host, "goals", () => paintGoals(host)); return []; }
  const goals = (data.intents || []);
  const active = goals.filter((g) => g.status === "active");
  const rest = goals.filter((g) => g.status !== "active");
  host.innerHTML = `
    <h2 class="section-title">goals <span class="meta" style="font-weight:400">— standing watches over everything that flows in</span></h2>
    ${active.map((g) => `
      <div class="card goal-card" data-goal="${esc(g.name)}" data-goal-id="${esc(g.id)}">
        <div class="goal-title"><b>${esc(g.name)}</b>
          ${g.matches ? `<a class="statchip goal-matches"
             href="#/search/${encodeURIComponent(g.query)}"
             title="episodes this goal has caught">${g.matches} caught${g.unseen_matches ? ` · ${g.unseen_matches} new` : ""}</a>` : ""}
        </div>
        <div class="goal-chips">
          ${g.sphere ? `<span class="typebadge">${esc(g.sphere)}</span>` : ""}
          ${(g.projects || []).map((p) => `<span class="task-tag project-chip" data-project="${esc(p)}"
            title="project this goal advances — click to open, × to unlink">◈ <span class="project-open" style="cursor:pointer">${esc(p)}</span>
            <button class="goal-proj-rm" data-project="${esc(p)}" title="unlink">×</button></span>`).join("")}
          <button class="btn btn-quiet goal-link-project" title="link a project this goal advances">+ project</button>
        </div>
        <div class="goal-note">
          ${g.primary_note
            ? `<button class="goal-note-open" data-note="${esc(g.primary_note[0])}" title="open the goal's description note">✎ ${esc(g.primary_note[1])}</button>`
            : `<button class="btn btn-quiet goal-note-new" title="write this goal's description as a note">+ goal note</button>`}
        </div>
        <div class="goal-queries">
          ${g.sub_queries.map((q) => `<span class="goal-q">${esc(q)}
            <button class="goal-q-rm" data-q="${esc(q)}" title="stop watching this term">×</button></span>`).join("")}
          ${g.sub_queries.length ? "" : `<span class="meta" style="color:var(--ink-mute)">watch terms are being drawn up — or add your own →</span>`}
          <span class="goal-q-add"><input placeholder="+ watch term (e.g. fusion energy)"
            title="terms are matched against everything that flows in — and the whole record, immediately"></span>
        </div>
        <div class="tend-actions">
          <button class="btn btn-quiet goal-edit" title="edit this goal">edit ✎</button>
          <button class="btn btn-quiet" data-goal-status="achieved" title="mark this goal achieved">mark achieved ✓</button>
          <button class="btn btn-quiet" data-goal-status="abandoned" title="stop pursuing this goal">abandon</button>
        </div>
        <div class="goal-edit-strip" hidden>
          <input class="ge-name" value="${esc(g.name)}" placeholder="name">
          <input class="ge-query" value="${esc(g.query)}" placeholder="what are you after?"
            title="changing the statement redraws the watch terms">
          <button class="btn ge-save">save</button>
        </div>
      </div>`).join("")}
    ${rest.length ? `<details class="tend-confirmed"><summary class="meta">${rest.length} resolved</summary>
      ${rest.map((g) => `<div class="meta" style="padding:2px 0">${esc(g.name)} — ${esc(g.status)}</div>`).join("")}
    </details>` : ""}
    <div class="searchbar" style="margin-top:var(--s3); flex-wrap:wrap">
      <input id="goal-name" placeholder="name" style="flex:0.5">
      <input id="goal-query" placeholder="what are you after? (plain words)">
      <select id="goal-sphere">${["work", "personal", "family", "health"]
        .map((s) => `<option>${s}</option>`).join("")}</select>
      <button class="btn" id="goal-add">watch</button>
    </div>`;
  host.querySelectorAll("[data-goal-status]").forEach((button) => {
    button.onclick = async () => {
      const name = button.closest(".goal-card").dataset.goal;
      await apiPost(`/v1/intents/${encodeURIComponent(name)}`, {
        actor: ACTOR,
        status: button.dataset.goalStatus,
      });
      paintGoals(host);
    };
  });
  // project chip → open the project card; × unlinks; "+ project" adds
  host.querySelectorAll(".goal-card .project-chip .project-open").forEach((el) => {
    el.onclick = () => window.__openPersonModal?.(el.closest(".project-chip").dataset.project);
  });
  host.querySelectorAll(".goal-proj-rm").forEach((rm) => {
    rm.onclick = async () => {
      const goal = rm.closest(".goal-card").dataset.goal;
      await apiPost("/v1/goals/project", { actor: ACTOR, goal, project: rm.dataset.project, link: false });
      paintGoals(host);
    };
  });
  // the goal's 1:1 description NOTE
  host.querySelectorAll(".goal-note-open").forEach((btn) => {
    btn.onclick = () => window.__openNoteById?.(btn.dataset.note);
  });
  host.querySelectorAll(".goal-note-new").forEach((btn) => {
    btn.onclick = async () => {
      const { goal, goalId } = btn.closest(".goal-card").dataset;
      try {
        const r = await apiPost("/v1/notes", {
          actor: ACTOR, title: `${goal} — goal notes`,
          body: `# ${goal}\n\n`, scope: "work", primary_for: goalId,
        });
        window.__openNoteById?.(r.id);
        setTimeout(() => paintGoals(host), 400);
      } catch (err) { toast(`Couldn't make its note: ${err.message}`); } // it may have one in the vault
    };
  });
  host.querySelectorAll(".goal-link-project").forEach((btn) => {
    btn.onclick = async () => {
      const goal = btn.closest(".goal-card").dataset.goal;
      // inline picker — no browser prompt (styled inputs only)
      const wrap = document.createElement("span");
      wrap.style.position = "relative";
      wrap.innerHTML = `<input class="rel-ctx" placeholder="project… (Enter to create+link)">
        <div class="ne-mention-pop ne-pop-under" hidden></div>`;
      btn.replaceWith(wrap);
      const input = wrap.querySelector("input");
      const pop = wrap.querySelector(".ne-mention-pop");
      input.focus();
      const readProjects = async (retry) => {
        try { return await api("/v1/projects"); }
        catch { loadError(pop, "projects", retry); return null; }
      };
      const link = async (name) => {
        const n = name.trim();
        if (!n) return;
        const data = await readProjects(() => link(name));
        if (!data) return;
        const { projects } = data;
        if (!(projects || []).some((p) => p.name.toLowerCase() === n.toLowerCase()))
          await apiPost("/v1/projects", { actor: ACTOR, name: n });
        await apiPost("/v1/goals/project", { actor: ACTOR, goal, project: n });
        paintGoals(host);
      };
      const suggest = async () => {
        const q = input.value.trim();
        if (q.length < 1) { pop.hidden = true; return; }
        const data = await readProjects(suggest);
        if (!data) return;
        const { projects } = data;
        const hits = (projects || []).filter((p) => p.name.toLowerCase().includes(q.toLowerCase())).slice(0, 6);
        if (!hits.length) { pop.hidden = true; return; }
        pop.innerHTML = hits.map((p) => `<button class="ne-mention-opt" data-name="${esc(p.name)}">◈ ${esc(p.name)}</button>`).join("");
        pop.hidden = false;
        pop.querySelectorAll(".ne-mention-opt").forEach((o) => o.onclick = () => link(o.dataset.name));
      };
      input.addEventListener("input", suggest);
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") link(input.value);
        if (e.key === "Escape") paintGoals(host);
      });
    };
  });
  // goal editing: name, statement (redraws the watch), description
  host.querySelectorAll(".goal-edit").forEach((button) => {
    button.onclick = () => {
      const strip = button.closest(".goal-card").querySelector(".goal-edit-strip");
      strip.hidden = !strip.hidden;
    };
  });
  host.querySelectorAll(".ge-save").forEach((button) => {
    button.onclick = async () => {
      const cardEl = button.closest(".goal-card");
      const name = cardEl.dataset.goal;
      const body = {
        actor: ACTOR,
        query: cardEl.querySelector(".ge-query").value.trim() || undefined,
      };
      const newName = cardEl.querySelector(".ge-name").value.trim();
      if (newName && newName !== name) body.new_name = newName;
      const result = await apiPost(`/v1/intents/${encodeURIComponent(name)}`, body);
      await paintGoals(host);
      if (result.restated) setTimeout(() => paintGoals(host), 8000);
    };
  });

  // watch-term editing: your direction outranks the LLM's suggestions
  host.querySelectorAll(".goal-q-rm").forEach((rm) => {
    rm.onclick = async () => {
      const name = rm.closest(".goal-card").dataset.goal;
      await apiPost(`/v1/intents/${encodeURIComponent(name)}/queries`, {
        actor: ACTOR, remove: [rm.dataset.q],
      });
      paintGoals(host);
    };
  });
  host.querySelectorAll(".goal-q-add input").forEach((input) => {
    input.addEventListener("keydown", async (e) => {
      if (e.key !== "Enter" || !input.value.trim()) return;
      const name = input.closest(".goal-card").dataset.goal;
      await apiPost(`/v1/intents/${encodeURIComponent(name)}/queries`, {
        actor: ACTOR, add: [input.value.trim()],
      });
      // the backlog scan runs in the background — give it a beat
      setTimeout(() => paintGoals(host), 2500);
      paintGoals(host);
    });
  });
  host.querySelector("#goal-add").onclick = async () => {
    const name = host.querySelector("#goal-name").value.trim();
    const query = host.querySelector("#goal-query").value.trim();
    if (!name || !query) return;
    await apiPost("/v1/intents", {
      actor: ACTOR,
      name,
      query,
      sphere: host.querySelector("#goal-sphere").value,
    });
    await paintGoals(host);
    // setup (LLM decomposition + backlog scan) lands within seconds;
    // repaint to show the drawn-up terms and what history already matched
    setTimeout(() => paintGoals(host), 8000);
  };
  return goals;
}

/* ————— mount ————— */

let recentExercises = [];

/* "from your plugins": each enabled plugin's declared desk widget as a
   small sandboxed iframe (same isolation as plugin pages — plugin JS
   never runs in this origin). Invisible when nothing declares one. */
/* ————— mail waiting on you (0.5.92): threads triage marked as needing a
   reply, a time, or a look — each with the words that decided it. ————— */
let mailPoll = null;

// Gmail in the right account: /u/<address>/ picks it by address (0.5.98;
// /u/0/ is whichever account the browser signed in to first).
function gmailBase(account) {
  return account && account.includes("@")
    ? `https://mail.google.com/mail/u/${encodeURIComponent(account)}/`
    : "https://mail.google.com/mail/u/0/";
}

async function paintMail(host) {
  if (!host) return;
  let data;
  try { data = await api("/v1/mail/threads?state=open&limit=30"); } catch { loadError(host, "mail", () => paintMail(host)); return; }
  // reply drafts (0.5.94): the latest per thread
  let drafted;
  try { drafted = await api("/v1/mail/drafts?limit=100"); }
  catch { loadError(host, "reply drafts", () => paintMail(host)); return; }
  const latest = {};
  for (const d of drafted.drafts || []) if (d.thread_id && !latest[d.thread_id]) latest[d.thread_id] = d;
  const writer = drafted.drafter?.writer;
  const draftLine = (d) => {
    if (!d) return "";
    if (d.state === "requested" || d.state === "writing") {
      return writer
        ? `<div class="meta">drafting a reply on ${esc(writer)}…</div>`
        : `<div class="meta">this waits: none of your machines watches Gmail, and drafts are written where it's watched</div>`;
    }
    if (d.state === "failed") return `<div class="meta">the draft didn't work: ${esc(d.error || "unknown")}</div>`;
    const fill = (d.placeholders || []).length
      ? ` · fill in: ${d.placeholders.map((p) => esc(p)).join(", ")}` : "";
    return `<details class="meta"><summary>a reply is in your Gmail Drafts${fill} —
        <a href="${esc(gmailBase(d.account))}#drafts" target="_blank" rel="noopener noreferrer">open Drafts ↗</a></summary>
        <div style="white-space:pre-wrap; margin-top:var(--s1)">${esc(d.body || "")}</div></details>`;
  };
  const pending = Object.values(latest).some((d) => d.state === "requested" || d.state === "writing");
  clearTimeout(mailPoll);
  if (pending) mailPoll = setTimeout(() => { if (host.isConnected) paintMail(host); }, 4000);
  const threads = data.threads || [];
  const err = data.triage?.last?.error;
  // mail held for a private memory an earlier version kept (sent only to a
  // viewer whose vault is open — virtual_source.rs MailHold)
  const held = data.triage?.held;
  host.hidden = false;
  if (!threads.length && !err && !held) { host.innerHTML = `<p class="meta">No mail is waiting for you.</p>`; return; }
  const label = { needs_reply: "reply", scheduling: "a time", opportunity: "a look" };
  const gmail = (id, account) => id
    ? `${gmailBase(account)}#search/${encodeURIComponent("rfc822msgid:" + id)}` : null;
  host.innerHTML = `
    <h2 class="section-title">Waiting on you <span class="meta">· ${threads.length} email${threads.length === 1 ? "" : "s"}</span></h2>
    ${err ? `<p class="meta">Sorting new mail failed last time: ${esc(err)}</p>` : ""}
    ${held ? `<p class="meta">New mail is on hold: a private memory an earlier version saved
      (${esc(held.source)} ${esc(held.source_ref)}) can't be matched to its message, so with the
      vault locked no mail shows, and none is sorted, given to embers or drafted from. Take that
      memory out of the vault (promote the message again first to keep it private) and mail
      flows again.</p>` : ""}
    ${threads.map((t) => `
      <div class="mail-row" data-thread="${esc(t.id)}" style="padding:var(--s2) 0; border-bottom:1px solid var(--line)">
        <div class="task-row" style="flex-wrap:wrap; align-items:baseline">
          <b>${esc(t.subject || "(no subject)")}</b>
          <span class="meta">${esc(t.last_from)}</span>
          <span class="task-tag plain-tag">needs ${esc(label[t.state] || t.state)}</span>
          ${t.due_by ? `<span class="task-tag">by ${esc(t.due_by)}</span>` : ""}
        </div>
        ${t.why ? `<div class="meta">${esc(t.why)}</div>` : ""}
        ${draftLine(latest[t.id])}
        <div class="mail-draft-form" hidden style="margin-top:var(--s1)">
          <input class="mail-say" type="text" maxlength="2000" placeholder="what should it say? (optional — e.g. yes, but next week)" style="width:100%">
          <label class="meta"><input class="mail-all" type="checkbox"> copy everyone on it</label>
          <button class="btn mail-draft-go">draft it</button>
          <span class="meta">it goes to your Gmail Drafts; nothing is sent</span>
        </div>
        <div class="tend-actions">
          <button class="btn btn-quiet mail-draft">${latest[t.id] ? "draft again" : "draft a reply"}</button>
          <button class="btn btn-quiet mail-act" data-state="done">done</button>
          <button class="btn btn-quiet mail-act" data-state="fyi">not needed</button>
          ${gmail(t.last_message_id, t.account) ? `<a class="btn btn-quiet" href="${esc(gmail(t.last_message_id, t.account))}" target="_blank" rel="noopener noreferrer">open in Gmail ↗</a>` : ""}
        </div>
      </div>`).join("")}`;
  host.querySelectorAll(".mail-draft").forEach((b) => {
    b.onclick = () => {
      const form = b.closest("[data-thread]").querySelector(".mail-draft-form");
      form.hidden = !form.hidden;
      if (!form.hidden) form.querySelector(".mail-say").focus();
    };
  });
  host.querySelectorAll(".mail-draft-form").forEach((form) => {
    const go = async () => {
      const row = form.closest("[data-thread]");
      const btn = form.querySelector(".mail-draft-go");
      btn.disabled = true;
      try {
        await apiPost(`/v1/mail/threads/${encodeURIComponent(row.dataset.thread)}/draft`, {
          say: form.querySelector(".mail-say").value.trim() || null,
          reply_all: form.querySelector(".mail-all").checked,
        });
        paintMail(host);
      } catch (e) { btn.disabled = false; toast(e.message); }
    };
    form.querySelector(".mail-draft-go").onclick = go;
    form.querySelector(".mail-say").onkeydown = (ev) => { if (ev.key === "Enter") go(); };
  });
  host.querySelectorAll(".mail-act").forEach((b) => {
    b.onclick = async () => {
      const row = b.closest("[data-thread]");
      try {
        await apiPost(`/v1/mail/threads/${encodeURIComponent(row.dataset.thread)}`, { state: b.dataset.state });
        paintMail(host);
      } catch (e) { toast(e.message); }
    };
  });
}

/* ————— standing orders (v78): the ones that need you — a run failed or ran
   out of time, waits for your OK, was missed while its machine was off,
   or its procedure's approved commit can't be run — as cards, then
   each order's state, last run and next run. ————— */
async function paintSupervisor(host) {
  if (!host) return;
  let d, given;
  try { [d, given] = await Promise.all([api("/v1/agents/digest"), loadHandoffs(api).catch(() => null)]); } catch { loadError(host, "agent updates", () => paintSupervisor(host)); return; }
  const c = d.counts || {};
  // agents' own tasks: a line per agent, never one per task (the digest leaves their runs out)
  const ownLines = given?.own_finished || [];
  const movedAll = (c.moved || 0) + ownLines.length;
  const total = movedAll + (c.stuck || 0) + (c.needs_you || 0);
  // what connected apps finished has no run, so the digest doesn't have it
  const byApps = (given?.finished || []).filter((f) => !f.job);
  if (!host.isConnected) return;
  host.hidden = false;
  if (!total && !(d.stopped || []).length && !byApps.length) { host.innerHTML = `<p class="meta">Nothing new from your agents.</p>`; return; }
  const when = (t) => (t || "").replace("T", " ").slice(0, 16);
  const link = (i, text) => `<a href="${esc(i.link || "#/agents")}">${text}</a>`;
  const moved = (i) => i.kind === "thread"
    ? `${link(i, `thread settled between ${esc((i.between || []).join(" and "))}`)}${
      i.summary ? ` — ${esc(i.summary.title)}` : ""}`
    : `<b>${esc(i.agent)}</b> ${i.status === "failed" ? "couldn't finish" : "finished"}: ${link(i,
      esc(i.report?.title || i.request))}`;
  const stuck = (i) => {
    if (i.kind === "order") {
      return `<b>${esc(i.agent)}</b> — order ${link(i, esc(i.order))}
        <span class="agent-status-tag" data-status="${esc(i.state)}">${esc(i.state)}</span>${i.why ? ` — ${esc(i.why)}` : ""}`;
    }
    if (i.kind === "budget") {
      return `<b>${esc(i.agent)}</b> ${link(i, i.level >= 100 ? "has used its monthly budget"
        : "is past 80% of its monthly budget")} ($${Number(i.spent_usd).toFixed(2)} of $${Number(i.budget_usd).toFixed(2)})`;
    }
    return `<b>${esc(i.agent)}</b> — ${link(i, esc(i.request))}: ${esc(i.why)}`;
  };
  const needs = (i) => {
    if (i.kind === "approval") return `<b>${esc(i.agent)}</b> asks to ${link(i, esc(i.what))}: ${esc(i.summary)}`;
    if (i.kind === "job") return `<b>${esc(i.from)}</b> suggests ${link(i, `work for ${esc(i.agent || "an agent")}`)}: “${esc(i.what)}”`;
    if (i.kind === "proposal") {
      return `<b>${esc(i.writer)}</b> proposes a post${i.target ? ` to ${esc(i.target)}` : ""} on ${link(i, esc(i.board))}`;
    }
    if (i.kind === "held_entry") return `<b>${esc(i.writer)}</b>'s entry on ${link(i, esc(i.board))} waits for your OK`;
    return `a message from <b>${esc(i.from)}</b> to <b>${esc(i.to)}</b> ${link(i, "waits for your OK")}`;
  };
  // stuck and needs-you: the first few, and how many more there are in all
  // (the counts are every item, listed or not)
  const group = (title, items, line, total) => items.length ? `
    <div class="digest-group"><div class="meta"><b>${title}</b></div>
      ${items.slice(0, 8).map((i) => `<div class="meta digest-item">${line(i)}</div>`).join("")}
      ${total > 8 ? `<div class="meta"><a href="#/agents">and ${total - 8} more on the Agents page →</a></div>` : ""}
    </div>` : "";
  // what moved comes a page at a time, oldest first: the whole page shows,
  // and "I've looked" acknowledges just that page — the next look shows
  // what came after it
  const movedItems = d.moved || [];
  const movedRows = [...movedItems.map(moved),
    ...ownLines.map((l) => `<b>${esc(l.agent)}</b> — agents' own tasks: ${esc(ownFinished(l))}`)];
  const movedLater = Math.max(0, (c.moved || 0) - movedItems.length);
  const movedGroup = movedRows.length ? `
    <div class="digest-group"><div class="meta"><b>moved</b>${movedLater
      ? ` <span class="meta">— the ${movedItems.length} oldest; ${movedLater} more after these</span>` : ""}</div>
      ${movedRows.map((r) => `<div class="meta digest-item">${r}</div>`).join("")}
    </div>` : "";
  host.innerHTML = `
    <h2 class="section-title">Your agents
      <a class="meta desk-panel-link" href="#/agents">on the Agents page →</a></h2>
    <div class="digest-counts">
      <span class="meta digest-count"><b>${movedAll}</b> moved since ${esc(when(d.since))} UTC</span>
      <span class="meta digest-count"><b>${c.stuck || 0}</b> stuck</span>
      <span class="meta digest-count"><b>${c.needs_you || 0}</b> need you</span>
    </div>
    ${(d.stopped || []).length ? `<div class="meta">⏹ stopped: ${d.stopped.map(esc).join(", ")}</div>` : ""}
    ${group("needs you", d.needs_you || [], needs, c.needs_you || 0)}
    ${group("stuck", d.stuck || [], stuck, c.stuck || 0)}
    ${movedGroup}
    ${group("finished by connected apps", byApps, (f) => `<b>${esc(f.agent)}</b> says it's done: ${esc(f.description)}${
      f.result ? ` — ${esc(f.result)}` : ""}`, byApps.length)}
    ${movedRows.length ? `<div class="tend-actions"><button class="btn btn-quiet desk-digest-seen">${movedLater
      ? "I've looked — show the next" : "I've looked"}</button></div>` : ""}`;
  const seen = host.querySelector(".desk-digest-seen");
  if (seen) seen.onclick = async () => {
    seen.disabled = true;
    try {
      await apiPost("/v1/agents/digest/seen", { as_of: d.as_of });
      paintSupervisor(host);
    } catch (e) { seen.disabled = false; toast(e.message); }
  };
}

async function paintPluginWidgets(host) {
  if (!host) return;
  let widgets;
  try { widgets = (await api("/v1/plugins/ui")).desk || []; }
  catch { loadError(host, "Ember widgets", () => paintPluginWidgets(host)); return; }
  if (!host.isConnected) return;
  if (!widgets.length) { host.innerHTML = `<p class="meta">No Ember widgets enabled.</p>`; return; }
  host.className = "desk-panel";
  host.innerHTML = `<h2 class="section-title">from your embers</h2>`;
  for (const w of widgets) {
    const wrap = document.createElement("div");
    wrap.style.marginBottom = "var(--s2)";
    wrap.innerHTML = `
      <div class="meta" style="margin-bottom:4px">${(w.label || w.plugin)
        .replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]))}</div>
      <iframe sandbox="allow-scripts" src="/plugins/${encodeURIComponent(w.plugin)}/ui/${w.page}"
        style="width:100%;height:${Math.min(Math.max(w.height || 160, 80), 480)}px;border:0;border-radius:8px;background:transparent"></iframe>`;
    const frame = wrap.querySelector("iframe");
    // Once, on the widget's first load (an older daemon or a disabled ember
    // answers no token: the widget renders tokenless).
    handOver(frame, {
      token: async () => (await apiPost(`/v1/plugins/${encodeURIComponent(w.plugin)}/ui-token`, {})).token,
    });
    openLinks(frame);
    host.append(wrap);
  }
}

/* ————— shared with you (v46): what connected brains pin to this desk.
   Live-queried from each friend's node (nothing is copied — un-sharing
   on their side makes it vanish here); collaborative checklists tick
   straight back into THEIR record; fork = the one explicit copy. ————— */
async function paintSharedRail(host) {
  if (!host) return;
  let data;
  try { data = await api("/v1/friends/shared"); }
  catch { loadError(host, "shared work", () => paintSharedRail(host)); return; }
  const groups = (data.shared || []).filter((g) =>
    (g.tasks?.length || 0) + (g.notes?.length || 0) + (g.relationships?.length || 0) > 0);
  if (!groups.length) { host.innerHTML = `<p class="meta">Nothing is shared with you yet.</p>`; return; }
  host.hidden = false;
  host.innerHTML = `
    <h2 class="section-title">shared with you</h2>
    ${groups.map((g) => `
      <div class="shared-group" data-friend="${esc(g.friend)}">
        <div class="meta" style="margin-bottom:var(--s1)">
          ${window.friendAvatar?.(g.friend, {
            entity: g.entity, emoji: g.profile?.emoji, color: g.profile?.color,
            avatar: g.profile?.avatar, displayName: g.profile?.name || g.friend,
            title: `${g.profile?.name || g.friend} — shares these with you · click for their card`,
          }) || ""} <b>from ${esc(g.profile?.name || g.friend)}'s hearth</b></div>
        ${(g.tasks || []).map((t) => `
          <div class="shared-task${t.status === "done" ? " pm-task-done" : ""}" data-task="${esc(t.id)}">
            <div>${esc(t.description)}
              ${t.remind_at ? `<span class="meta"> · due ${esc(t.remind_at.slice(0, 10))}</span>` : ""}
              ${t.status === "done" ? `<span class="kind">done</span>` : ""}
              <button class="linkish shared-fork" data-kind="task" data-id="${esc(t.id)}"
                title="copy to MY desk (yours from then on)">⧉</button></div>
            ${(t.payload?.items || []).map((it, i) => `
              <label class="check-item${it.done ? " done" : ""}" style="cursor:${t.collaborate ? "pointer" : "default"}">
                <input type="checkbox" class="shared-check" data-task="${esc(t.id)}" data-i="${i}"
                  data-text="${esc(it.text)}" ${it.done ? "checked" : ""} ${t.collaborate ? "" : "disabled"}>
                <span>${esc(it.text)}</span></label>`).join("")}
          </div>`).join("")}
        ${(g.notes || []).map((n) => `
          <div class="meta shared-note-row">✎ ${esc(n.title)}
            <button class="linkish shared-fork" data-kind="note" data-id="${esc(n.id)}"
              title="copy into MY notes">⧉</button></div>`).join("")}
        ${(g.relationships || []).map((r) => `
          <div class="meta">◉ ${esc(r.name)} — ${esc(r.kind || "")}${r.note ? ` · ${esc(r.note)}` : ""}</div>`).join("")}
      </div>`).join("")}`;
  host.querySelectorAll(".shared-check").forEach((box) => {
    const friend = box.closest(".shared-group").dataset.friend;
    box.onchange = async () => {
      const res = await apiPost(
        `/v1/friends/${encodeURIComponent(friend)}/tasks/${encodeURIComponent(box.dataset.task)}/toggle`,
        { index: +box.dataset.i, text: box.dataset.text, done: box.checked },
      ).catch((e) => ({ error: e.message }));
      if (res?.error) { box.checked = !box.checked; return; }
      box.closest(".check-item")?.classList.toggle("done", box.checked);
    };
  });
  host.querySelectorAll(".shared-fork").forEach((btn) => {
    const friend = btn.closest(".shared-group").dataset.friend;
    btn.onclick = async () => {
      btn.disabled = true;
      await apiPost(`/v1/friends/${encodeURIComponent(friend)}/fork`, {
        actor: ACTOR, kind: btn.dataset.kind, id: btn.dataset.id,
      }).catch(() => {});
      location.reload();
    };
  });
}

async function mountTasks(container, helpers) {
  ({ api, apiPost, confirmDanger, md: mdRender } = helpers);
  container.innerHTML = `
    <h1 class="pagehead">All tasks</h1>
    ${deskLinks}
    <div class="desk-main">
        <h2 class="section-title">To-do list
          <span class="meta" style="font-weight:300; font-size:0.8em; opacity:0.85">— <b>#tags</b> (#urgent · #daily · #today · #template-name) and <b>@mentions</b> both work here <i>and</i> in notes</span></h2>
        <div class="searchbar" style="flex-wrap:wrap">
          <input id="task-new-desc" placeholder="something to do…" style="flex:2; min-width:200px">
          <select id="task-new-kind">
            <option value="plain">task</option>
            <option value="checklist">checklist</option>
            <option value="workout">workout</option>
            <option value="form">form</option>
          </select>
          <select id="task-new-freq">
            <option value="one-time">once</option>
            <option value="daily">daily</option>
            <option value="weekly">weekly</option>
            <option value="monthly">monthly</option>
          </select>
          <select id="task-new-template" hidden></select>
          <select id="task-new-goal"><option value="">no goal</option></select>
          <input id="task-new-due" type="date" title="due date (optional; #today / #tomorrow also work)">
          <button class="btn btn-quiet" id="task-new-note-open" aria-expanded="false" aria-controls="task-new-note-row">Note</button>
          <button class="btn" id="task-new-add">add</button>
        </div>
        <div id="task-new-note-row" class="task-new-note" hidden><label>Note<textarea id="task-new-note" rows="4"></textarea></label></div>
        <p id="task-new-hint" class="meta adding-says" role="status"></p>
        <p id="task-new-said" class="meta adding-says" role="status"></p>
        <div id="desk-tasks"><div class="loading">Loading tasks…</div></div>
      </div>
    `;
  const tasksHost = container.querySelector("#desk-tasks");
  let templatesData, goalsData, exercisesData;
  try {
    [templatesData, goalsData, exercisesData] = await Promise.all([
      api("/v1/templates"), api("/v1/intents"), api("/v1/exercises/recent"),
    ]);
  } catch {
    if (!tasksHost.isConnected) return () => {};
    loadError(tasksHost, "task options", async () => {
      const values = [...container.querySelectorAll(".searchbar input, .searchbar select")]
        .map((el) => [el.id, el.value]);
      await mountTasks(container, helpers);
      for (const [id, value] of values) {
        const el = container.querySelector(`#${id}`);
        if (el) el.value = value;
      }
      container.querySelector("#task-new-kind")?.onchange?.();
    });
    container.querySelector("#task-new-add").disabled = true;
    return () => {};
  }
  if (!tasksHost.isConnected) return () => {};
  const templates = templatesData.templates || [];
  const goals = goalsData.intents || [];
  recentExercises = exercisesData.exercises || [];
  const openNoteEditor = buildNoteEditor(container, () => {}, confirmDanger);
  const taskId = decodeURIComponent(location.hash.split("/")[3] || "");
  askedFor = taskId;
  if (taskId) taskTagFilter = null;
  await paintTasks(tasksHost, templates, goals, openNoteEditor, { showId: taskId });
  if (!tasksHost.isConnected) return () => {};
  const asked = taskId && tasksHost.querySelector(`[data-task="${CSS.escape(taskId)}"], [data-past="${CSS.escape(taskId)}"]`);
  if (asked) {
    const drawer = asked.closest("details");
    if (drawer) drawer.open = true;
    const mark = asked.querySelector(".note-mark");
    mark.click();
    asked.scrollIntoView({ block: "start" });
    mark.focus({ preventScroll: true });
  }
  if (!container.querySelector("#task-new-kind")) return () => {};

  // Quick-add wiring: template picker appears for form tasks; goal
  // picker carries the active goals.
  const kindSel = container.querySelector("#task-new-kind");
  const templateSel = container.querySelector("#task-new-template");
  templateSel.innerHTML = templates.length
    ? templates.map((t) => `<option value="${esc(t.id)}">${esc(t.name)}</option>`).join("")
    : `<option value="">no templates — make one in Notes</option>`;
  kindSel.onchange = () => { templateSel.hidden = kindSel.value !== "form"; };
  const goalSel = container.querySelector("#task-new-goal");
  goalSel.innerHTML = `<option value="">no goal</option>` +
    goals.filter((g) => g.status === "active")
      .map((g) => `<option value="${esc(g.id)}">⭑ ${esc(g.name)}</option>`).join("");

  const noteEl = container.querySelector("#task-new-note");
  const noteBtn = container.querySelector("#task-new-note-open");
  const showNote = (focus, show = true) => {
    container.querySelector("#task-new-note-row").hidden = !show;
    noteBtn.setAttribute("aria-expanded", String(show));
    if (focus) noteEl.focus();
  };
  noteBtn.onclick = () => showNote(true, container.querySelector("#task-new-note-row").hidden);

  const add = async () => {
    const description = container.querySelector("#task-new-desc").value.trim();
    if (!description) return;
    const kind = kindSel.value;
    const body = {
      actor: ACTOR,
      kind,
      description,
      frequency: container.querySelector("#task-new-freq").value,
    };
    if (kind === "form" && templateSel.value) body.template_id = templateSel.value;
    if (kind === "checklist") body.payload = { items: [] };
    if (kind === "workout") body.payload = { exercises: [] };
    if (goalSel.value) body.goal_id = goalSel.value;
    const due = container.querySelector("#task-new-due").value;
    if (due) body.remind_at = `${due}T12:00:00Z`;
    if (noteEl.value.trim()) body.note = noteEl.value;
    const button = container.querySelector("#task-new-add");
    button.disabled = true;
    const sent = keepDraft();
    try {
      const created = await apiPost("/v1/tasks", body);
      draftAdded(sent);
      if (!tasksHost.isConnected) return;
      container.querySelector("#task-new-due").value = "";
      showNote(false, !!noteEl.value);
      container.querySelector("#task-new-said").innerHTML = addedSays(created);
      paintTasks(tasksHost, templates, goals, openNoteEditor, { flashId: created?.id });
    } catch (err) { toast(`Couldn't add task: ${err.message}`); }
    finally { button.disabled = false; }
  };
  container.querySelector("#task-new-add").onclick = add;
  // @ in a task works like @ in a note: pick from the list to link a
  // person ("Send report to @[Sam]") — they'll see it on their dossier.
  attachMentionTypeahead(container.querySelector("#task-new-desc"));
  attachMentionTypeahead(noteEl);
  wireAdding({ line: container.querySelector("#task-new-desc"), note: noteEl, hint: container.querySelector("#task-new-hint"), showNote,
    plain() { kindSel.value = "plain"; kindSel.onchange(); container.querySelector("#task-new-due").value = ""; } });
  container.querySelector("#task-new-desc").addEventListener("keydown", (e) => {
    if (e.key === "Enter") add();
  });

  // Ask handoff: an action suggestion prefills — the human saves.
  const prefillRaw = sessionStorage.getItem("hl-desk-prefill");
  if (prefillRaw) {
    sessionStorage.removeItem("hl-desk-prefill");
    try {
      const prefill = JSON.parse(prefillRaw);
      if (prefill.type === "goal") {
        sessionStorage.setItem("hl-desk-prefill", prefillRaw);
        location.hash = "#/desk/goals";
      } else {
        suggestDraft(prefill.description, prefill.note);
        showNote(false, !!noteEl.value);
        if (prefill.kind) kindSel.value = prefill.kind;
        if (prefill.due) container.querySelector("#task-new-due").value = prefill.due.slice(0, 10);
        container.querySelector("#task-new-desc").focus();
        toast("review the task, then press add — nothing saved yet");
      }
    } catch { /* stale prefill */ }
  }

  void mdRender;
  return () => {};
}

const deskLinks = `<nav class="view-links" aria-label="Desk views">
  <a href="#/desk">Desk</a><a href="#/desk/tasks">All tasks</a><a href="#/desk/projects">All projects</a>
  <a href="#/desk/goals">Goals</a><a href="#/desk/updates">All updates</a>
  <a href="#/agents/schedules">Schedules</a><a href="#/desk/mail">Mail waiting for you</a><a href="#/desk/shared">Shared work</a><a href="#/desk/embers">Ember widgets</a></nav>`;

/* a due day in words, by the reader's own calendar */
function dueText(at) {
  const day = at.slice(0, 10);
  const now = new Date();
  const iso = (n) => { const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + n);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };
  if (day < iso(0)) return `overdue since ${day}`;
  return day === iso(0) ? "due today" : day === iso(1) ? "due tomorrow" : `due ${day}`;
}

async function mountHome(container) {
  container.innerHTML = `<h1 class="pagehead">Desk</h1>
    <div class="zones">
    <div class="zone-col">
    <section id="home-decisions" class="zone zone-decide"><p>Loading decisions…</p></section>
    <section class="zone zone-tasks">${zoneHead("tasks", "Next actions", { href: "#/desk/tasks", link: "All tasks" })}
    <form id="quick-capture" class="quick-capture">
      <label for="capture-text" class="sr-only">Add a task</label>
      <div class="searchbar"><input id="capture-text" placeholder="Add a task…" required autocomplete="off">
        <label class="capture-for">For <select id="capture-for"><option value="">Me</option></select></label>
        <button class="btn" type="submit">Add</button>
        <button class="btn btn-quiet" type="button" id="capture-options" aria-expanded="false">Options</button></div>
      <p id="capture-hint" class="meta adding-says" role="status"></p>
      <div id="capture-fields" class="capture-fields" hidden>
        <label class="capture-note">Note<textarea id="capture-note" rows="3"></textarea></label>
        <label>Kind<select id="capture-kind"><option value="plain">Task</option><option value="checklist">Checklist</option>
          <option value="workout">Workout</option><option value="form">Form</option></select></label>
        <label>Date<input id="capture-date" type="date"></label>
        <label>Repeat<select id="capture-repeat"><option value="one-time">Once</option><option value="daily">Daily</option>
          <option value="weekly">Weekly</option><option value="monthly">Monthly</option></select></label>
        <label>Goal<select id="capture-goal"><option value="">No goal</option></select></label>
        <label id="capture-template-label" hidden>Template<select id="capture-template"></select></label>
        <div id="capture-load"></div>
      </div><p id="capture-status" class="meta" role="status"></p>
    </form>
      <div id="home-tasks"></div></section>
    </div>
    <div class="zone-col">
    <section id="home-updates" class="zone zone-agents"><p>Loading updates…</p></section>
    <section class="zone zone-projects">${zoneHead("projects", "Projects", { href: "#/desk/projects", link: "All projects" })}
      <div id="home-projects"></div><a class="section-link" href="#/desk/goals">Goals</a></section>
    <section class="zone zone-notes">${zoneHead("notes", "Recent notes", { href: "#/notes", link: "All notes" })}
      <div id="home-notes"></div></section>
    </div></div>
    <nav class="view-links" aria-label="More Desk views"><a href="#/desk/mail">Mail waiting for you</a>
      <a href="#/desk/shared">Shared work</a><a href="#/desk/embers">Ember widgets</a></nav>`;
  const get = (id) => container.querySelector(`#${id}`);
  const capture = get("quick-capture");
  const desc = get("capture-text");
  const kind = get("capture-kind");
  const note = get("capture-note");
  attachMentionTypeahead(desc);
  attachMentionTypeahead(note);
  let finished = [], ownLines = [], latest = null;
  // who a new task is for: always you to begin with, so a quick note never goes to an agent by accident
  const whoFor = (given) => {
    const select = get("capture-for"), now = select.value;
    const able = (given?.agents || []).filter((a) => !a.cannot);
    select.innerHTML = `<option value="">Me</option>${given && !given.ask?.cannot && able.length ? `<option value="ask">Let AI Choose the Agent</option>` : ""}${
      able.map((a) => `<option value="${esc(a.id)}">${esc(a.name)}</option>`).join("")}`;
    if ([...(select.options || [])].some((o) => o.value === now)) select.value = now;
  };
  const drawUpdates = () => {
    const host = get("home-updates");
    if (!latest || !host.isConnected) return;
    host.innerHTML = changed(latest, finished, ownLines);
    host.querySelectorAll("[data-reopen]").forEach((b) => { b.onclick = async () => {
      b.disabled = true;
      try {
        await apiPost(`/v1/tasks/${encodeURIComponent(b.dataset.reopen)}/uncomplete`, { actor: ACTOR });
        workTab = "mine";
        toast("Back on your list");
        tasks();
      } catch (err) { b.disabled = false; toast(`Couldn't reopen it: ${err.message}`); }
    }; });
  };
  let formTemplates = [];
  const details = (at, t) => paintTaskDetail(at, t, formTemplates, tasks);
  const tasks = async () => {
    const host = get("home-tasks");
    try {
      const [d, given] = await Promise.all([api("/v1/tasks?status=open&limit=500"), loadHandoffs(api).catch(() => null)]);
      if (!host.isConnected) return;
      const parts = groups(d.tasks || [], given);
      const putBack = holdOpen(host);
      const row = (t) => `<li class="home-task" data-task="${esc(t.id)}">
        ${t.kind === "plain" ? `<button class="task-done-btn" data-done="${esc(t.id)}" aria-label="Complete: ${esc(plainLine(t))}">✓</button>` : ""}
        <a href="#/desk/tasks/${encodeURIComponent(t.id)}" data-open="${esc(t.id)}" aria-expanded="false"><span>${esc(plainLine(t))}<span
          class="note-mark${t.note ? "" : " none"}">${noteMark}<span class="sr-only">${t.note ? `, ${noteSays(t.note)}` : ""}</span></span></span></a>
        ${t.remind_at ? `<span class="zone-tag${/^(?:overdue|due today)\b/.test(dueText(t.remind_at)) ? " tag-now" : ""}">${esc(dueText(t.remind_at))}</span>` : ""}
        ${handoffControls(t, given)}${stepsOf(given?.tasks?.[t.id])}</li>`;
      const rows = workTab === "own" ? parts.own.map(ownRow)
        : workTab === "agents" ? [...parts.agents.map(row), ...parts.other.map(otherRow)] : parts.mine.map(row);
      host.innerHTML = `${workTabs(parts, workTab)}<ul class="summary-list">${rows.slice(0, 5).join("")}</ul>`
        + (rows.length ? "" : `<p class="meta">${EMPTY[workTab]}</p>`)
        + (rows.length > 5 ? `<a class="section-link" href="#/desk/tasks">${rows.length - 5} more</a>` : "");
      wireTabs(host, tasks);
      whoFor(given);
      finished = given?.finished || [];
      ownLines = given?.own_finished || [];
      drawUpdates();
      wireHandoffs(host, d.tasks || [], given, { api, apiPost, moved: () => { tasks(); digest(); } });
      host.querySelectorAll("[data-done]").forEach((b) => { b.onclick = async () => {
        b.disabled = true;
        try {
          const done = await apiPost(`/v1/tasks/${encodeURIComponent(b.dataset.done)}/complete`, { actor: ACTOR });
          toast("Done");
          if (done?.note_prefill) buildNoteEditor(container, notes, confirmDanger)(null, done.note_prefill);
          tasks();
        } catch (err) { b.disabled = false; toast(`Couldn't complete task: ${err.message}`); }
      }; });
      // a click opens the task right here; one for a new tab, or what can't be read now, goes to its page
      host.querySelectorAll("[data-open]").forEach((a) => { a.onclick = async (e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        e.preventDefault();
        const row = a.closest("[data-task]"), task = (d.tasks || []).find((t) => t.id === a.dataset.open);
        let at = row.querySelector(".task-detail");
        if (at && opened.has(at)) { closeTask(at); return; }
        try {
          if (task.kind === "form") formTemplates = (await api("/v1/templates")).templates || [];
          if (task.kind === "workout") recentExercises = (await api("/v1/exercises/recent")).exercises || [];
        } catch { location.hash = a.hash; return; }
        if (!at) { at = document.createElement("div"); at.className = "task-detail"; row.append(at); }
        if (!opened.has(at)) openTask(at, task, details, `<a class="section-link" href="${esc(a.hash)}">Open in All tasks</a>`);
      }; });
      putBack(d.tasks || []);
    } catch {
      if (host.querySelectorAll(".editing").length) toast("Couldn't load tasks. What you were writing is still here.");
      else loadError(host, "tasks", tasks);
    }
  };
  const projects = async () => {
    const host = get("home-projects");
    try {
      const d = await api("/v1/projects");
      if (!host.isConnected) return;
      host.innerHTML = `<ul class="summary-list">${(d.projects || []).slice(0, 3).map((p) => `<li>
        <button class="linkish" data-project="${esc(p.id)}">${esc(preview(p.name, 85))}</button></li>`).join("")}</ul>`
        + (d.projects?.length ? "" : `<p class="meta">No projects yet.</p>`);
      host.querySelectorAll("[data-project]").forEach((b) => { b.onclick = () => window.__openPersonModal?.(b.dataset.project); });
    } catch { loadError(host, "projects", projects); }
  };
  const notes = async () => {
    const host = get("home-notes");
    try {
      const d = await api("/v1/notes?limit=3&tasks=no");
      if (!host.isConnected) return;
      host.innerHTML = `<ul class="summary-list">${(d.notes || []).slice(0, 3).map((n) => `<li>
        <a href="#/notes/${encodeURIComponent(n.id)}">${esc(preview(n.title || "Untitled", 85))}</a></li>`).join("")}</ul>`
        + (d.notes?.length ? "" : `<p class="meta">No notes yet.</p>`);
    } catch { loadError(host, "notes", notes); }
  };
  let looks = 0; // one look may answer after a later one
  const digest = async () => {
    const updatesHost = get("home-updates"), decisionsHost = get("home-decisions"), look = ++looks;
    try {
      const d = await api("/v1/agents/digest");
      if (!updatesHost.isConnected || look !== looks) return;
      latest = d;
      drawUpdates();
      try {
        const c = await api("/v1/agents/checks");
        if (!decisionsHost.isConnected || look !== looks) return;
        drawJobs(decisionsHost, () => { decisionsHost.innerHTML = decisions(d, c.tasks) + stuckLine(d); }, { api, apiPost,
          answered: async ({ given, mine }) => {
            if (given || mine) workTab = given ? "agents" : "mine";
            await Promise.all([digest(), tasks()]);
          } });
      } catch { if (decisionsHost.isConnected && look === looks) loadError(decisionsHost, "decisions", digest); }
    } catch {
      if (!updatesHost.isConnected || look !== looks) return;
      loadError(updatesHost, "updates", digest);
      loadError(decisionsHost, "decisions", digest);
    }
  };
  let optionsLoaded = false;
  const options = async () => {
    try {
      const [t, g] = await Promise.all([api("/v1/templates"), api("/v1/intents")]);
      if (!capture.isConnected) return;
      get("capture-template").innerHTML = (t.templates || []).map((t) => `<option value="${esc(t.id)}">${esc(t.name)}</option>`).join("");
      get("capture-goal").innerHTML = `<option value="">No goal</option>` + (g.intents || []).filter((g) => g.status === "active")
        .map((g) => `<option value="${esc(g.id)}">${esc(g.name)}</option>`).join("");
      get("capture-load").innerHTML = "";
      optionsLoaded = true;
    } catch { if (capture.isConnected) loadError(get("capture-load"), "capture options", options); }
  };
  const showOptions = (show) => {
    get("capture-fields").hidden = !show;
    get("capture-options").setAttribute("aria-expanded", String(show));
    if (show && !optionsLoaded) options();
  };
  get("capture-options").onclick = () => showOptions(get("capture-fields").hidden);
  kind.onchange = () => { get("capture-template-label").hidden = kind.value !== "form"; };
  wireAdding({ line: desc, note, hint: get("capture-hint"), showNote(focus) { showOptions(true); if (focus) note.focus(); },
    plain() { kind.value = "plain"; kind.onchange(); get("capture-date").value = ""; } });
  capture.onsubmit = async (e) => {
    e.preventDefault();
    if (!desc.value.trim()) return;
    const button = capture.querySelector('[type="submit"]');
    button.disabled = true;
    const body = { actor: ACTOR, description: desc.value.trim(), kind: kind.value, frequency: get("capture-repeat").value };
    if (get("capture-date").value) body.remind_at = `${get("capture-date").value}T12:00:00Z`;
    if (get("capture-goal").value) body.goal_id = get("capture-goal").value;
    if (kind.value === "form") body.template_id = get("capture-template").value;
    if (kind.value === "checklist") body.payload = { items: [] };
    if (kind.value === "workout") body.payload = { exercises: [] };
    if (note.value.trim()) body.note = note.value;
    const sent = keepDraft();
    try {
      const made = await apiPost("/v1/tasks", body);
      draftAdded(sent);
      if (!capture.isConnected) return;
      get("capture-status").innerHTML = addedSays(made);
      get("capture-date").value = "";
      const to = get("capture-for").value;
      get("capture-for").value = "";
      const gave = to && body.kind !== "workout" && await openGive({ ...body, ...made }, { api, apiPost, to });
      workTab = gave ? "agents" : "mine";
      tasks();
    } catch (err) { if (capture.isConnected) get("capture-status").textContent = `Couldn't add task: ${err.message}`; }
    finally { button.disabled = false; if (capture.isConnected) desc.focus(); }
  };
  await Promise.all([tasks(), projects(), notes(), digest()]);
  if (!capture.isConnected) return;
  // back from another window or device: what waits may have been answered there
  const back = () => {
    if (!capture.isConnected) globalThis.document.removeEventListener("visibilitychange", back);
    else if (globalThis.document.visibilityState === "visible" && !container.querySelector('[data-job][aria-busy="true"]')) digest();
  };
  globalThis.document?.addEventListener("visibilitychange", back);
  const prefillRaw = sessionStorage.getItem("hl-desk-prefill");
  if (prefillRaw) {
    try {
      const p = JSON.parse(prefillRaw);
      if (p.type === "goal") { location.hash = "#/desk/goals"; return; }
      sessionStorage.removeItem("hl-desk-prefill");
      suggestDraft(p.description, p.note);
      if (p.kind) kind.value = p.kind;
      if (p.due) get("capture-date").value = p.due.slice(0, 10);
      kind.onchange();
      showOptions(true);
      desc.focus();
    } catch { sessionStorage.removeItem("hl-desk-prefill"); }
  }
}

export async function mount(container, helpers) {
  ({ api, apiPost, confirmDanger, md: mdRender } = helpers);
  container.classList.add("desk-view");
  const part = location.hash.split("/")[2] || "";
  if (part === "tasks") return mountTasks(container, helpers);
  const views = { projects: ["All projects", paintProjects], goals: ["Goals", paintGoals],
    updates: ["All updates", paintSupervisor], mail: ["Mail waiting for you", paintMail],
    shared: ["Shared work", paintSharedRail], embers: ["Ember widgets", paintPluginWidgets] };
  if (views[part]) {
    const [title, paint] = views[part];
    container.innerHTML = `<h1 class="pagehead">${title}</h1>${deskLinks}<div id="desk-${part}" class="desk-panel"></div>`;
    const host = container.querySelector(`#desk-${part}`);
    await paint(host);
    if (part === "goals") {
      const raw = sessionStorage.getItem("hl-desk-prefill");
      if (raw && host.querySelector("#goal-name")) {
        try {
          const p = JSON.parse(raw);
          host.querySelector("#goal-name").value = p.name || "";
          host.querySelector("#goal-query").value = p.query || "";
          if (p.sphere) host.querySelector("#goal-sphere").value = p.sphere;
          host.querySelector("#goal-name").focus();
          sessionStorage.removeItem("hl-desk-prefill");
        } catch { sessionStorage.removeItem("hl-desk-prefill"); }
      }
    }
  } else await mountHome(container);
  return () => {};
}
