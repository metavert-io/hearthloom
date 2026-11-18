// The Ask panel's plan form, in Node: the real assets/plan.js against a
// stubbed server. Posting a plan on a new board makes the board first and
// the entry second; whatever goes wrong, the board is made once — a plan
// too long for one entry makes none, and a post that fails after the board
// was made is tried again on it (the form picks it), never by making it a
// second time, which the server refuses as a duplicate name.
// Node built-ins only. `cargo test` runs it (dashboard.rs,
// test_a_plan_makes_its_new_board_once); by hand: node tests/plan/post.mjs
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const assets = process.env.ASSETS || path.resolve(here, "../../crates/hearthloom-daemon/assets");
const { postPlan, planText, NEW_BOARD, ENTRY_CHARS, PLAN_STEPS } = await import(
  pathToFileURL(path.join(assets, "plan.js")).href
);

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

// The longest plan Ask can draft fits one entry.
const longest = {
  title: "t".repeat(500),
  steps: Array.from({ length: PLAN_STEPS + 5 }, () => ({
    agent: "a".repeat(500), do: "d".repeat(5000), reports: "r".repeat(5000),
  })),
};
assert.ok([...planText(longest)].length <= ENTRY_CHARS);

console.log("plan post: ok");
