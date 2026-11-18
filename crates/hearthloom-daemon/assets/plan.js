/* ————— a plan Ask drafted → the owner's own entry on a board ————— */
// The parts of the plan form (app.js `openPlanForm`) with no page in them,
// so `tests/plan/post.mjs` runs the same code in Node: the text the owner
// reads and edits, and the post the owner confirms.

// Characters a reader can't see (tag letters, bidi controls, zero-widths):
// Ask's draft becomes the owner's words only as the owner sees it.
export const UNSEEN_RE = /[\u{E0000}-\u{E007F}\u{200B}-\u{200F}\u{202A}-\u{202E}\u{2060}-\u{2064}\u{2066}-\u{2069}\u{FEFF}\u{061C}\u{180E}]/gu;
export const PLAN_STEPS = 12;
// What one board entry holds, in characters as the server counts them
// (`ENTRY_CHARS`, core store/coordination.rs).
export const ENTRY_CHARS = 8000;
// The board picker's value for "a new board…".
export const NEW_BOARD = "__new";

export function planClean(s, max) {
  return String(s ?? "").replace(UNSEEN_RE, "").replace(/\s+/g, " ").trim().slice(0, max);
}
export function planSteps(spec) {
  return (Array.isArray(spec.steps) ? spec.steps : []).slice(0, PLAN_STEPS)
    .filter((s) => s && typeof s === "object");
}
// The text the owner reads, edits and posts — built here from the spec's
// fields, one line each, never taken as the model wrote it.
export function planText(spec) {
  const lines = [`Plan: ${planClean(spec.title, 120) || "untitled"}`];
  // bounded so twelve steps stay inside one board entry
  planSteps(spec).forEach((s, i) => {
    const reports = planClean(s.reports, 160);
    lines.push(`${i + 1}. ${planClean(s.agent, 60) || "(no agent named)"} — ${planClean(s.do, 300)}`
      + (reports ? ` (reports: ${reports})` : ""));
  });
  return lines.join("\n");
}

// The owner's "post as my entry". `form` is what the form holds now: the
// text, the board picked (or NEW_BOARD) and the new board's name, title and
// compartment. Everything that can be checked here is checked before
// anything is written, so a plan too long for one entry makes no board. A
// new board is made first and handed to `made` at once, for the form to
// pick it: a post that fails after that (the network, a busy node, a text
// the server refuses) is tried again on the board made, never makes it a
// second time. Throws with the reason; returns the board posted on.
export async function postPlan(form, { apiPost, made }) {
  const text = String(form.text ?? "").replace(UNSEEN_RE, "").trim();
  if (!text) throw new Error("the plan is empty");
  const length = [...text].length;
  if (length > ENTRY_CHARS) {
    throw new Error(`the plan is ${length} characters; a board entry holds at most ${ENTRY_CHARS} — shorten it`);
  }
  let board = form.board;
  if (board === NEW_BOARD) {
    const name = String(form.name ?? "").trim();
    if (!name) throw new Error("give the new board a name (lowercase, - and _)");
    const res = await apiPost("/v1/boards", {
      name, title: String(form.title ?? "").trim(), compartment: form.compartment,
    });
    board = res.board.name;
    made(res.board);
  }
  await apiPost(`/v1/boards/${encodeURIComponent(board)}/entries`, { text });
  return board;
}
