import { esc, linked, marked } from "/assets/words.js";

export const preview = (s, max = 120) => {
  const text = String(s || "").replace(/\s+/g, " ").trim();
  return text.length > max ? `${text.slice(0, max)}…` : text;
};

export function loadError(host, name, retry) {
  host.hidden = false;
  host.innerHTML = `<p class="load-error" role="status">Couldn't load ${esc(name)}.
    <button class="btn btn-quiet load-retry">Retry</button></p>`;
  host.querySelector(".load-retry").onclick = retry;
}

export function ownerChecks(tasks) {
  return (tasks || []).flatMap((t) => t.status !== "done" ? [] :
    (t.checks?.checks || []).filter((c) => c.check.kind === "owner" && !c.answered)
      .map((c) => ({ kind: "check", id: `${t.id}/${c.index}`, agent: t.agent,
        summary: c.check.question, link: "#/agents/decisions" })));
}

export function decisionItems(digest, checks) {
  return [...(digest.needs_you || []), ...ownerChecks(checks)];
}

export function decisionLine(i) {
  if (i.kind === "approval") return `${i.agent}: ${i.what} — ${i.summary}`;
  if (i.kind === "check") return `${i.agent}: ${i.summary}`;
  if (i.kind === "job") return `${i.from} suggests work for ${i.agent || "an agent"}: ${i.what}`;
  if (i.kind === "held_entry") return `${i.writer}: allow an entry on ${i.board}`;
  if (i.kind === "proposal") return `${i.writer}: answer a proposed post on ${i.board}`;
  return `${i.from} → ${i.to}: allow a message`;
}

// One mark per idea, the same on Desk, Agents and Tend.
const MARKS = {
  decide: `<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16.5v.01"/>`,
  tasks: `<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M8 12.5l2.7 2.7L16 9.5"/>`,
  agents: `<rect x="4.5" y="8" width="15" height="11" rx="3"/><path d="M12 8V4.5M9 13v1M15 13v1"/>`,
  projects: `<path d="M3.5 7a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>`,
  notes: `<path d="M6 3.5h8.5L19 8v12.5H6zM14 3.5V8.5h5M9 13h7M9 16.5h5"/>`,
  people: `<circle cx="9" cy="9" r="3.5"/><path d="M3 19.5c.4-3.500 2.700-5.500 6-5.500s5.600 2 6 5.500M16 6a3.200 3.200 0 0 1 0 6.200M18 14.800c1.800.8 2.800 2.500 3 4.700"/>`,
  watch: `<path d="M2.500 12S6 5.500 12 5.500 21.500 12 21.500 12 18 18.500 12 18.500 2.500 12 2.500 12z"/><circle cx="12" cy="12" r="2.700"/>`,
};

export const agentMark = `<svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true">${MARKS.agents}</svg>`;
export const noteMark = `<svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true">${MARKS.notes}</svg>`;

// The heading of a zone: mark, name, how many, and the way to the rest.
export function zoneHead(kind, title, { count = 0, href = "", link = "" } = {}) {
  return `<header class="zone-head"><h2 class="section-title"><svg class="zone-mark" viewBox="0 0 24 24" aria-hidden="true">${
    MARKS[kind]}</svg>${esc(title)}${count ? ` <span class="zone-count">${esc(count)}</span>` : ""}</h2>${
    href ? `<a class="section-link" href="${esc(href)}">${esc(link)}</a>` : ""}</header>`;
}

// The same facts as decisionLine, in parts, so like lines up with like.
function decisionParts(i) {
  if (i.kind === "approval") return [i.agent, i.what, i.summary];
  if (i.kind === "check") return [i.agent, "check a result", i.summary];
  if (i.kind === "held_entry") return [i.writer, "board entry", `Allow an entry on ${i.board}`];
  if (i.kind === "proposal") return [i.writer, "proposed post", `Answer a proposed post on ${i.board}`];
  return [i.from, "message", `Allow a message to ${i.to}`];
}

/// A TASK SOMEBODY SUGGESTS FOR AN AGENT (the digest's `job`): who would do what, who says so, and the
/// owner's answers. Its words are another's, so they stand in quotes and never beside ours without them;
/// `drawJobs` (handoff.js) makes it work.
export function jobCard(j) {
  const ready = j.agent_id && !j.cannot;
  const why = ready ? "" : j.cannot || (j.agent ? `You have no agent called “${preview(j.agent, 80)}”.` : "It names no agent.");
  const act = (name, label, quiet = true) => `<button type="button" class="btn${quiet ? " btn-quiet" : ""}" data-act="${name}"
    aria-label="${esc(`${label}: ${preview(j.what, 80)}`)}">${label}</button>`;
  return `<li class="job-card" data-job="${esc(j.id)}" tabindex="-1">
    <p class="job-line"><b>${j.agent_id ? marked(preview(j.agent, 60)) : "No agent yet"}</b> <q>${linked(j.what)}</q></p>
    <p class="meta">Suggested by ${marked(preview(j.from, 60))}. Nothing has started.${why ? ` ${marked(why)}` : ""}${j.note_left ? ` ${esc(j.note_left)}` : ""}</p>
    <div class="job-full" role="region" aria-label="Full instructions" tabindex="-1" hidden></div>
    <p class="job-error" role="alert" hidden></p>
    <div class="job-acts">${ready ? act("start", j.has_note ? "Start…" : "Start", false) : act("change", "Choose an agent", false)}
      ${ready ? act("change", "Change") : ""}${act("dismiss", "Dismiss")}
      ${j.has_note ? `<button type="button" class="linkish" data-act="read" aria-expanded="false">Full instructions</button>` : ""}</div></li>`;
}

/// The first few, as they came (approvals first: a run waits on each), but one row is kept for a suggested
/// task, or a few approvals would hide it.
function firstFew(items, limit) {
  const few = items.slice(0, limit), job = items.find((i) => i.kind === "job");
  return !job || few.includes(job) ? few : [...few.slice(0, -1), job];
}

export function decisions(digest, checks, limit = 3) {
  const items = decisionItems(digest, checks);
  const total = Number(digest.counts?.needs_you || 0) + ownerChecks(checks).length;
  const shown = firstFew(items, limit);
  if (!total) return `<p class="zone-clear">Nothing is waiting for you.</p>`;
  return `${zoneHead("decide", "Needs your decision", { count: total, href: "#/agents/decisions", link: "All decisions" })}
    <ul class="summary-list">${shown.map((i) => {
      if (i.kind === "job") return jobCard(i);
      const [who, what, text] = decisionParts(i);
      return `<li><a class="decision-row" href="${esc(i.kind === "held_entry" || i.kind === "proposal"
        ? i.link : "#/agents/decisions")}"><b>${esc(preview(who, 40))}</b><span class="decision-text">${esc(preview(text, 120))}</span>
        <span class="zone-tag">${esc(preview(what, 40))}</span></a></li>`;
    }).join("")}</ul>`;
}

// Work that can't go on by itself, and stopped agents: one line, only when there is something.
export function stuckLine(digest) {
  const n = Number(digest.counts?.stuck || 0), stopped = digest.stopped || [];
  const parts = [n ? `${n} piece${n === 1 ? "" : "s"} of agent work stuck` : "",
    stopped.length ? `${esc(preview(stopped.join(", "), 60))} stopped` : ""].filter(Boolean);
  return parts.length ? `<p class="stuck-line"><a class="section-link" href="#/desk/updates"><span class="${
    n ? "state-bad" : "meta"}">${parts.join(" · ")}</span></a></p>` : "";
}

const HOW = { said: "says it's done", checked: "finished, checked", you: "finished, you confirmed" };

/// What one agent finished of agents' own tasks: one line, however many.
export const ownFinished = (l) => [l.done ? `finished ${l.done}` : "", l.not_done ? `couldn't finish ${l.not_done}` : ""]
  .filter(Boolean).join(", ");

// `finished`: to-dos agents closed (handoff.js), each once, in place of its run. `lines`: agents' own
// tasks, a line per agent (the digest leaves their runs out).
export function changed(digest, finished = [], lines = [], limit = 3) {
  const closed = finished.filter((f) => !digest.since || f.at > digest.since);
  const jobs = new Set(closed.map((f) => f.job).filter(Boolean));
  const items = [...closed.map((f) => ({ ...f, kind: "todo" })),
    ...(digest.moved || []).filter((i) => !jobs.has(i.task)), ...lines.map((l) => ({ ...l, kind: "own" }))].slice(0, limit);
  const total = Number(digest.counts?.moved || 0) + lines.length + closed.filter((f) => !f.job).length;
  const row = (i) => i.kind === "thread"
    ? ["Thread settled", "", i.summary?.title || (i.between || []).join(" and ")]
    : [i.agent, i.status === "failed" ? "couldn't finish" : "finished", i.report?.title || i.request];
  return `${zoneHead("agents", "Since you last looked", { count: Math.max(total, items.length),
      href: "#/desk/updates", link: "All updates" })}
    <ul class="summary-list">${items.map((i) => {
      if (i.kind === "todo") {
        return `<li class="closed-row"><a class="update-row" href="${i.job && i.agent_id
          ? `#/agents/${esc(encodeURIComponent(i.agent_id))}/tasks/${esc(encodeURIComponent(i.job))}` : "#/desk/tasks"}"><span class="meta">${esc(preview(i.agent, 40))}
          <span class="state-ok">${HOW[i.how] || "finished"}</span></span><span>${esc(preview(i.description, 120))}${
          i.result ? ` <span class="meta">${esc(preview(i.result, 160))}</span>` : ""}</span></a>
          <button class="btn btn-quiet" data-reopen="${esc(i.id)}" aria-label="Reopen: ${esc(preview(i.description, 80))}">Reopen</button></li>`;
      }
      if (i.kind === "own") {
        return `<li><a class="update-row" href="#/agents/${esc(encodeURIComponent(i.agent_id))}"><span class="meta">${
          esc(preview(i.agent, 40))}</span><span>Agents' own tasks: ${esc(ownFinished(i))}</span></a></li>`;
      }
      const [who, state, text] = row(i);
      return `<li><a class="update-row" href="${esc(i.link || "#/agents/runs")}"><span class="meta">${esc(preview(who, 40))}${
        state ? ` <span class="${i.status === "failed" ? "state-bad" : "state-ok"}">${state}</span>` : ""}</span>
        <span>${esc(preview(text, 120))}</span></a></li>`;
    }).join("")}</ul>
    ${items.length ? "" : `<p class="meta">No new results.</p>`}`;
}
