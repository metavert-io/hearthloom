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

// A board's name as the server takes one: lowercase letters, digits, - and _.
export function boardSlug(s) {
  return String(s ?? "").toLowerCase().replace(/[^a-z0-9_-]/g, "-").slice(0, 64);
}

// Which board the form picks for the board Ask named. `listed` is every
// board `/v1/boards` lists, whatever its status. Only an active board is
// offered (agents write on no other); the board Ask named is picked when it
// is one, matched by its name as written or as a board's name would be
// spelled. A new board never takes a name a board has already — an
// archived one too, which the server refuses as a duplicate — so a name
// Ask gave that an archived board holds picks "a new board" with no name
// and a note saying why. A board the vault holds isn't listed while the
// viewer's vault is locked (the list says nothing of what the vault holds),
// so its name can be offered for a new board then; the server refuses it as
// a duplicate and the form says so. Returns { boards, pick, name, note }:
// the boards offered, the board picked (or NEW_BOARD), the new board's
// name, a note.
export function planBoardChoice(listed, wantedRaw) {
  const all = (Array.isArray(listed) ? listed : []).filter((b) => b && typeof b.name === "string");
  const boards = all.filter((b) => b.status === "active");
  const wanted = planClean(wantedRaw, 64);
  const slug = boardSlug(wanted);
  const found = wanted ? all.find((b) => b.name === wanted) || all.find((b) => b.name === slug) : null;
  if (found && found.status === "active") return { boards, pick: found.name, name: "", note: "" };
  if (found) {
    return {
      boards, pick: NEW_BOARD, name: "",
      note: `the board ${found.name} is ${planClean(found.status, 20) || "closed"} — agents can't write on it; pick a board or name a new one`,
    };
  }
  if (!wanted) return { boards, pick: boards.length ? boards[0].name : NEW_BOARD, name: "", note: "" };
  return { boards, pick: NEW_BOARD, name: slug, note: "" };
}

// What the form says beside each agent the plan names, for the board
// picked: whether it is yours, whether it is stopped, and whether it can
// read the board (its clearance names it — the board's `readers`, lowercase
// names). Readers that couldn't be read (null) leave it untold, never "can
// read": the check fails closed.
export function agentNotes(named, cards, board, readers) {
  return named.map((name) => {
    const card = cards.find((c) => String(c.name || "").toLowerCase() === name.toLowerCase());
    let note;
    if (!card) note = "no agent of yours has this name";
    else if (card.stopped) note = "stopped — it takes no work until you start it again";
    else if (board === NEW_BOARD) note = "name the new board in its clearance so it can read it";
    else if (!Array.isArray(readers)) note = "can't tell whether it can read this board — the board couldn't be read";
    else if (readers.includes(name.toLowerCase())) note = "can read this board";
    else note = "can't read this board — its clearance doesn't name it";
    return { name, note };
  });
}

// The check the form runs on every pick of a board: it reads the board
// picked (`fetchBoard`, which throws when it can't) and shows the notes for
// it — only while it is the latest check, the form is still there
// (`alive`: posted or cancelled while the board was read, it is gone, and
// `picked` and `show` would reach for what isn't) and the same board is
// still picked, so a slow answer for an earlier pick never writes over the
// notes of the board picked since. Resolves whether it showed its notes.
export function agentChecker({ named, cards, picked, fetchBoard, show, alive }) {
  let latest = 0;
  return async () => {
    const mine = ++latest;
    const board = picked();
    let readers = null;
    if (board !== NEW_BOARD) {
      try {
        const got = await fetchBoard(board);
        readers = Array.isArray(got?.readers)
          ? got.readers.map((r) => String(r?.name || "").toLowerCase())
          : null;
      } catch {
        readers = null;
      }
    }
    if (mine !== latest || !alive() || picked() !== board) return false;
    show(agentNotes(named, cards, board, readers));
    return true;
  };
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
    // the form may be gone (cancelled mid-post): the board exists now, so
    // the entry is still posted on it
    try { made(res.board); } catch { /* nothing to update */ }
  }
  await apiPost(`/v1/boards/${encodeURIComponent(board)}/entries`, { text });
  return board;
}
