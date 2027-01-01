// handoff.js — the Desk's list as the place work is asked for: whose turn each to-do is (yours, an
// agent's, or agents among themselves), and giving one to an agent. The owner picks an agent, or lets
// AI choose the agent; the choice is remembered on the server, so it is the default on every device.
import { containDialog } from "/assets/dialogs.js";
import { agentMark } from "/assets/supervision.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

export const loadHandoffs = (api) => api("/v1/tasks/handoffs");

const UNDER_WAY = ["choosing", "given", "needs_you", "queued", "running"];

// Where a handed-over to-do stands: words, tone, and where a click goes.
function standing(h) {
  const who = h.agent || "The agent";
  const work = h.agent_id && !h.pull ? `#/agents/${encodeURIComponent(h.agent_id)}` : "#/agents";
  const results = h.agent_id && !h.pull ? `${work}/results` : "";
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
/// title and `text`; without a `text`, the whole of what was sent, so every field is shown by its name.
export function proposalBody(p, md) {
  const c = p.content;
  if (!c || typeof c !== "object") return `<div class="md">${md(String(c ?? ""))}</div>`;
  const said = (v) => typeof v === "string" ? v : JSON.stringify(v);
  if (p.kind === "assignment") { // never saved: a to-do takes its words and what done means
    const words = [c.text, c.description, c.request, c.content, c.body].find((v) => typeof v === "string") || "";
    return `<div class="md">${md(words || JSON.stringify(c))}</div>
      ${c.done_when ? `<p class="meta">Done when: ${esc(said(c.done_when))}</p>` : ""}
      ${c.agent ? `<p class="meta">It suggests ${esc(said(c.agent))}.</p>` : ""}`;
  }
  if (typeof c.text === "string") {
    const title = typeof c.title === "string" && !c.text.startsWith(c.title) ? c.title : "";
    return `${title ? `<p><b>${esc(title)}</b></p>` : ""}<div class="md">${md(c.text)}</div>
      ${p.reads_like_work && c.done_when ? `<p class="meta">Done when: ${esc(said(c.done_when))}</p>` : ""}`;
  }
  return Object.entries(c).filter(([k, v]) => k !== "kind" || v !== p.kind)
    .map(([k, v]) => `<p><span class="meta">${esc(k)}:</span> ${esc(said(v))}</p>`).join("");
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

const words = (task) => {
  const items = task.kind === "checklist" ? (task.payload?.items || []).filter((i) => !i.done) : [];
  return task.description + items.map((i) => `\n- ${i.text ?? i.label ?? i.name ?? ""}`).join("");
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

/// The dialog. Resolves true once the to-do was handed over. A task with no id yet is made by its
/// `make` when the owner gives it, never before.
export async function openGive(task, { api, apiPost, to = "" }) {
  const overlay = document.createElement("div");
  overlay.className = "confirm-overlay";
  overlay.innerHTML = `<div class="confirm-card give-card"><h3>Give this to an agent</h3><p>Loading your agents…</p></div>`;
  document.body.append(overlay);
  return new Promise((resolve) => {
    let release = () => {};
    const close = (given) => { overlay.remove(); release(); resolve(given === true); };
    release = containDialog(overlay, close, "Give this to an agent");
    overlay.onclick = (e) => { if (e.target === overlay) close(); };
    loadHandoffs(api).then((data) => {
      if (!overlay.isConnected) return;
      const choices = [{ id: "ask", name: "Let AI Choose the Agent", cannot: data.ask.cannot,
        about: "Ask looks up what the task needs, picks the agent that fits, and briefs it. It takes a minute or so." },
      ...data.agents.map((a) => ({ ...a, about: a.pull
        ? "A connected app: it sees this the next time it looks at its tasks" : [a.role, a.node].filter(Boolean).join(" · ") }))];
      const able = choices.filter((c) => !c.cannot);
      const chosen = able.find((c) => c.id === to) || able.find((c) => c.id === data.last) || able[0];
      overlay.innerHTML = `<form class="confirm-card give-card"><h3>Give this to an agent</h3>
        <label class="give-label" for="give-words">What to do</label>
        <textarea id="give-words" rows="3" maxlength="4000" required>${esc(words(task))}</textarea>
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
        <div class="confirm-actions"><button type="button" class="btn btn-quiet give-cancel">Cancel</button>
          <button class="btn give-ok" ${chosen ? "" : "disabled"}></button></div></form>`;
      const form = overlay.querySelector("form");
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
      form.querySelector("a")?.addEventListener("click", () => close());
      (form.querySelector('[name="give-to"]:checked') || form.querySelector(".give-cancel")).focus();
      form.onsubmit = async (e) => {
        e.preventDefault();
        ok.disabled = true;
        try {
          task.id ||= await task.make();
          await apiPost(`/v1/tasks/${encodeURIComponent(task.id)}/give`,
            { to: picked().id, request: form.querySelector("textarea").value,
              done_when: form.elements.when.value, decides: form.elements.decides.value });
          close(true);
        } catch (err) {
          const said = form.querySelector(".give-error");
          said.hidden = false;
          said.textContent = `Couldn't hand it over: ${err.message}`;
          ok.disabled = false;
        }
      };
    }, (err) => { overlay.querySelector("p").textContent = `Couldn't load your agents: ${err.message}`; });
  });
}
