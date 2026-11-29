// The Ask panel's plan form, in Node: the real assets/plan.js against a
// stubbed server. Posting a plan on a new board makes the board first and
// the entry second; whatever goes wrong, the board is made once — a plan
// too long for one entry makes none, and a post that fails after the board
// was made is tried again on it (the form picks it), never by making it a
// second time, which the server refuses as a duplicate name. The board the
// form picks for the one Ask named is an active one, and a new board never
// takes the name of one that exists (archived too); the notes beside the
// agents a plan names fail closed when the board can't be read, and only
// the latest check, for the board picked now, writes them — and none once
// the form is gone.
// Node built-ins only. `cargo test` runs it (dashboard.rs,
// test_a_plan_makes_its_new_board_once); by hand: node tests/plan/post.mjs
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const assets = process.env.ASSETS || path.resolve(here, "../../crates/hearthloom-daemon/assets");
const {
  postPlan, planText, planBoardChoice, agentNotes, agentChecker, NEW_BOARD, ENTRY_CHARS, PLAN_STEPS,
} = await import(pathToFileURL(path.join(assets, "plan.js")).href);

// The server: boards by name (a name taken is refused, as the store does),
// entries per board; an entry write can be made to fail.
const boards = new Map([["release-board", []]]);
const asked = [];
let entryFails = null;
const apiPost = async (url, body) => {
  asked.push(url);
  if (url === "/v1/boards") {
    if (boards.has(body.name)) throw new Error(`there is a board named ${body.name} already`);
    boards.set(body.name, []);
    return { board: { name: body.name, title: body.title || body.name } };
  }
  const entry = url.match(/^\/v1\/boards\/([^/]+)\/entries$/);
  if (entry) {
    const name = decodeURIComponent(entry[1]);
    if (!boards.has(name)) throw new Error(`no board named ${name}`);
    if (entryFails) throw new Error(entryFails);
    if (!body.text.trim() || [...body.text].length > 8000) {
      throw new Error("an entry holds 1 to 8000 characters");
    }
    boards.get(name).push(body.text);
    return { entry: { writer: "owner", body: body.text } };
  }
  throw new Error(`unexpected request ${url}`);
};
const made = (prefix) => asked.filter((url) => url === prefix).length;

// The form as the page keeps it; `made` picks the board the post made, as
// the page's select does.
const form = { board: NEW_BOARD, name: "launch-plan", title: "", compartment: "area:work" };
const deps = { apiPost, made: (board) => { form.board = board.name; } };

// 1. The owner edited the plan past what one entry holds: nothing is
// written, no board made.
form.text = "a step ".repeat(1200); // 8,400 characters
await assert.rejects(postPlan(form, deps), /8399 characters/);
assert.equal(asked.length, 0, "nothing asked of the server");
assert.equal(boards.has("launch-plan"), false);
assert.equal(form.board, NEW_BOARD);

// 2. Shortened; the board is made, but the entry write fails (a busy node).
const spec = {
  title: "Ship the release",
  steps: [{ agent: "helper-agent", do: "collect the changelog", reports: "a list on the board" }],
};
form.text = planText(spec);
entryFails = "the node is busy; try again";
await assert.rejects(postPlan(form, deps), /busy/);
assert.equal(made("/v1/boards"), 1);
assert.equal(form.board, "launch-plan", "the form now picks the board it made");

// 3. Tried again: posted on that board, the board not made again.
entryFails = null;
assert.equal(await postPlan(form, deps), "launch-plan");
assert.equal(made("/v1/boards"), 1, "the board is made once");
assert.deepEqual(boards.get("launch-plan"), [planText(spec)]);

// An existing board is posted on directly, and nothing invisible is posted.
const onExisting = { board: "release-board", text: "Plan: ​hidden‮\n1. x — y" };
assert.equal(await postPlan(onExisting, deps), "release-board");
assert.deepEqual(boards.get("release-board"), ["Plan: hidden\n1. x — y"]);
assert.equal(made("/v1/boards"), 1);

// An empty plan or a new board without a name writes nothing.
const before = asked.length;
await assert.rejects(postPlan({ board: "release-board", text: " ​ " }, deps), /empty/);
await assert.rejects(postPlan({ board: NEW_BOARD, name: " ", text: "x" }, deps), /name/);
assert.equal(asked.length, before);

// 4. Cancelled mid-post: the form is gone, so updating it throws; the board
// was made, so the entry is still posted on it (made once).
const cancelled = { board: NEW_BOARD, name: "gone-plan", title: "", compartment: "area:work", text: "1. x — y" };
const goneDeps = { apiPost, made: () => { throw new TypeError("the form is gone"); } };
assert.equal(await postPlan(cancelled, goneDeps), "gone-plan");
assert.deepEqual(boards.get("gone-plan"), ["1. x — y"]);
assert.equal(made("/v1/boards"), 2, "made once: one board for each of the two new-board plans");

// The longest plan Ask can draft fits one entry.
const longest = {
  title: "t".repeat(500),
  steps: Array.from({ length: PLAN_STEPS + 5 }, () => ({
    agent: "a".repeat(500), do: "d".repeat(5000), reports: "r".repeat(5000),
  })),
};
assert.ok([...planText(longest)].length <= ENTRY_CHARS);

// THE BOARD PICKED. Only active boards are offered; the board Ask named is
// picked when it is one (also as a board's name would be spelled); a new
// board never takes a name a board has already — an archived one too.
const listed = [
  { name: "release-board", status: "active" },
  { name: "old-launch", status: "archived" },
  { name: "ops", status: "active" },
];
const offered = (c) => c.boards.map((b) => b.name);
let choice = planBoardChoice(listed, "release-board");
assert.deepEqual(offered(choice), ["release-board", "ops"]);
assert.equal(choice.pick, "release-board");
assert.equal(planBoardChoice(listed, "Release Board").pick, "release-board");
choice = planBoardChoice(listed, "old-launch");
assert.equal(choice.pick, NEW_BOARD);
assert.equal(choice.name, "", "never the archived board's name");
assert.match(choice.note, /old-launch is archived/);
assert.equal(planBoardChoice(listed, "Old Launch").name, "");
choice = planBoardChoice(listed, "Next Launch");
assert.deepEqual([choice.pick, choice.name, choice.note], [NEW_BOARD, "next-launch", ""]);
assert.equal(planBoardChoice(listed, "").pick, "release-board");
assert.equal(planBoardChoice([], "").pick, NEW_BOARD);
// a new board named so posts nothing the server refuses as a duplicate
form.board = NEW_BOARD;
form.name = planBoardChoice([...boards.keys()].map((name) => ({ name, status: "archived" })),
  "launch-plan").name;
await assert.rejects(postPlan({ ...form, text: "x" }, deps), /name/);

// THE AGENTS' NOTES fail closed: readers that couldn't be read never say an
// agent can read the board.
const cards = [{ name: "helper-agent" }, { name: "scout-agent" }, { name: "paused-agent", stopped: true }];
const named = ["helper-agent", "scout-agent", "paused-agent", "nobody"];
const notesOf = (notes) => Object.fromEntries(notes.map(({ name, note }) => [name, note]));
let notes = notesOf(agentNotes(named, cards, "release-board", ["helper-agent"]));
assert.equal(notes["helper-agent"], "can read this board");
assert.match(notes["scout-agent"], /can't read this board/);
assert.match(notes["paused-agent"], /stopped/);
assert.match(notes.nobody, /no agent of yours/);
notes = notesOf(agentNotes(named, cards, "release-board", null));
for (const name of ["helper-agent", "scout-agent"]) {
  assert.match(notes[name], /can't tell/, name);
}
assert.ok(Object.values(notes).every((n) => n !== "can read this board"));
assert.match(notesOf(agentNotes(named, cards, NEW_BOARD, null))["helper-agent"], /name the new board/);

// THE CHECK SHOWS THE BOARD PICKED NOW: a slow answer for an earlier pick
// never writes over the notes of the board picked since, and a board that
// can't be read is untold.
let pick = "release-board";
const answers = new Map();
const fetchBoard = (board) => new Promise((resolve, reject) => {
  answers.set(board, { resolve, reject });
});
const shown = [];
const check = agentChecker({
  named: ["helper-agent"], cards, picked: () => pick, fetchBoard,
  show: (notes) => shown.push(notes[0].note), alive: () => true,
});
const first = check(); // release-board, slow
pick = "ops";
const second = check();
answers.get("ops").resolve({ readers: [] });
assert.equal(await second, true);
answers.get("release-board").resolve({ readers: [{ name: "helper-agent" }] });
assert.equal(await first, false, "the earlier pick's answer is dropped");
assert.deepEqual(shown, ["can't read this board — its clearance doesn't name it"]);
// the board can't be read: untold, never "can read"
const third = check();
answers.get("ops").reject(new Error("the node is busy"));
assert.equal(await third, true);
assert.match(shown.at(-1), /can't tell/);
// an answer with no readers at all is untold too
const fourth = check();
answers.get("ops").resolve({});
await fourth;
assert.match(shown.at(-1), /can't tell/);
// THE CHECK STOPS WHEN THE FORM IS GONE (posted, or cancelled, while the
// board was read): it reaches for nothing of the form and shows nothing.
let there = true;
const ofTheForm = (what) => {
  if (!there) throw new TypeError(`the form is gone: ${what}`);
};
const gone = agentChecker({
  named: ["helper-agent"], cards, fetchBoard, alive: () => there,
  picked: () => { ofTheForm("picked"); return pick; },
  show: (notes) => { ofTheForm("show"); shown.push(notes[0].note); },
});
const shownBefore = shown.length;
const fifth = gone();
there = false;
answers.get("ops").resolve({ readers: [{ name: "helper-agent" }] });
assert.equal(await fifth, false, "nothing shown once the form is gone");
assert.equal(shown.length, shownBefore);

console.log("plan post: ok");
