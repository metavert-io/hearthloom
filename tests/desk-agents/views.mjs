// Offline rendering checks: no browser, Hearthloom node, socket or external dependency.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const assets = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../crates/hearthloom-daemon/assets");
const source = (name) => fs.readFileSync(path.join(assets, name), "utf8")
  .replace(/^import .*?;\n/gms, "").replace(/^export /gm, "");
const summaries = new Function(`${source("supervision.js")}\nreturn {decisions, changed, stuckLine, ownerChecks, decisionLine, preview, loadError, zoneHead, agentMark};`)();
const sees = new Function(`${source("sees.js")}\nreturn {anySees, changedSees, endsItsKey, seesSection, seesSwitches, setSees, wireSees};`)();
const told = new Function(`${source("messages.js")}\nreturn {commsSection, logRow, logSection, newestLine, wireComms, wireLog};`)();
const channels = new Function("changedSees", "seesSwitches", `${source("channels.js")}\nreturn {channelCard, chosenIn, zoneOf};`)(sees.changedSees, sees.seesSwitches);
const body = { isConnected: true, innerHTML: "", querySelector: () => null, querySelectorAll: () => [] };
const target = { innerHTML: "", classList: { add() {} }, querySelector: () => body };
const configuration = new Function("loadError", `${source("configuration.js")}\nreturn { disclosure, wireDirty, directoryRows, escape };`)(summaries.loadError);
const access = new Function("esc", `${source("agent-access.js")}\nreturn { accessSummary, actionSummary, effectiveRules, retainGroups, restoreGroups };`)(configuration.escape);
const context = { ...summaries, ...configuration, ...access, focusHeading() {}, seesSection: sees.seesSection, wireSees() {},
  commsSection: told.commsSection, logSection: told.logSection, newestLine: told.newestLine, wireComms() {}, wireLog() {}, connectionsSection: () => "", wireConnections() {},
  location: { hash: "#/agents" }, CSS: { escape: (s) => s } };
// Give the renderer its DOM host without adding a production test export.
const render = new Function(...Object.keys(context), "argumentsTarget", `${source("agents.js")}
  return {approvalRows, rosterCard, agentCard, paint, mount,
    state: (d, p = "") => { data = d; routePath = p; view = argumentsTarget; ui.openAgent = p.split("/")[0]; }};`)(...Object.values(context), target);
const count = (html) => (html.match(/<(?:button|input|select|textarea|a|summary)\b/g) || []).length;
const words = (html) => html.replace(/<[^>]*>/g, " ").trim().split(/\s+/).length;
const roster = ["Marketing lead", "Research assistant", "Code helper"].map((name, i) => ({
  id: `ag_${i}`, name, harness: "claude_code", harness_label: "Claude Code", enabled: true,
  host: { live: true, node: "Demo", knows_stop: true }, charter: {}, running: [], queued: [],
  orders: [{ name: ["Weekly marketing plan", "Morning reading list", "Dependency check"][i], enabled: false, state: "paused" }],
}));
const data = { errors: [], locked: false, roster: { agents: roster }, digest: { counts: { needs_you: 0 }, needs_you: [] },
  checks: [], catalog: [], agents: [], elsewhere: [], tasks: [], classes: [], presets: [], policy: { modes: {} },
  recipes: [], contributions: [], tools: {}, connections: {}, orders: [], boards: [], held_messages: [] };
render.state(data);
render.paint();
assert.equal((body.innerHTML.match(/data-roster=/g) || []).length, 3);
assert.equal((body.innerHTML.match(/roster-stop/g) || []).length, 3);
assert.equal((body.innerHTML.match(/data-agent=/g) || []).length, 0);
assert.match(body.innerHTML, /host connected/);
assert.match(body.innerHTML, /Schedules paused/);
assert.doesNotMatch(body.innerHTML, /No role set/);
const asked = [];
await render.mount(target, {api: async (url) => {
  asked.push(url);
  if (url === "/v1/agents/roster") return {locked: false, agents: roster};
  if (url === "/v1/agents/digest") return data.digest;
  if (url === "/v1/agents/checks") return {tasks: []};
  throw new Error(`Unexpected overview request: ${url}`);
}});
assert.ok(!asked.includes("/v1/agents"), "overview doesn't load configuration");
const overviewHTML = target.innerHTML.replace(/<div id="agents-body">[\s\S]*$/, body.innerHTML);
assert.ok(words(overviewHTML) <= 350);
assert.ok(count(overviewHTML) <= 24);
console.log(`Demo-shaped Agents: ${words(overviewHTML)} words, ${count(overviewHTML)} controls.`);
for (const route of ["decisions", "decisions/25/50", "schedules", "messages", "runs", "recipes", "connections", "rules", "add", "ag_0/work", "ag_0/results", "ag_0/messages"]) {
  render.state(data, route);
  assert.doesNotThrow(() => render.paint(), route);
}
render.state({...data, approvals_next: 50, messages_next: 75}, "decisions/25/50");
render.paint();
assert.match(body.innerHTML, /#\/agents\/decisions\/50\/50/);
assert.match(body.innerHTML, /#\/agents\/decisions\/25\/75/);
assert.match(body.innerHTML, /Previous approvals/);
const clipped = render.approvalRows([{ id: "a", input_clipped: 200000, input_shown: [{field: "command", text: "<script>bad()</script>"}] }]);
assert.doesNotMatch(clipped, /data-yes="1"/);
assert.match(clipped, /data-yes="0"/);
assert.match(clipped, /incomplete/);
assert.match(clipped, /&lt;script&gt;/);
const whole = render.approvalRows([{ id: "a", input_shown: [{field: "command", text: "x⟦U+200B⟧"}] }]);
assert.match(whole, /data-yes="1"/);
assert.match(whole, /<mark class="unseen">/);
assert.match(render.approvalRows([{ id: "a", agent_id: "ag_0", input_shown: [] }]), /Marketing lead: Allow this action/);
assert.match(render.approvalRows([{ id: "a", input_shown: [{field: "c", text: "l\n".repeat(40)}] }]), /41 lines/);
const checks = [{ id: "t", agent: "Tester", status: "done", checks: { checks: [
  {index: 0, check: {kind: "owner", question: "Ready?"}, answered: false},
  {index: 1, check: {kind: "owner", question: "Already answered"}, answered: true},
  {index: 2, check: {kind: "file", path: "a"}, answered: false},
] } }];
assert.equal(summaries.ownerChecks(checks).length, 1);
assert.equal(summaries.ownerChecks([{...checks[0], status: "running"}]).length, 0);
const digest = {counts: {needs_you: 110, moved: 300}, needs_you: Array.from({length: 30}, (_, i) =>
  ({kind: "approval", id: String(i), agent: "Agent", what: "act", summary: "<unsafe>"})),
  moved: Array.from({length: 30}, () => ({agent: "Agent", request: "A result", status: "done", link: "#/agents"}))};
const decisions = summaries.decisions(digest, checks);
assert.equal((decisions.match(/<li>/g) || []).length, 3);
assert.match(decisions, /zone-count">111</);
assert.doesNotMatch(decisions, /data-yes/);
assert.match(decisions, /&lt;unsafe&gt;/);
const updates = summaries.changed(digest);
assert.equal((updates.match(/<li>/g) || []).length, 3);
const closed = summaries.changed({...digest, since: "2026-01-01", moved: [{task: "at_1", request: "same work"}], counts: {moved: 1}},
  [{id: "f1", description: "<x>", agent: "Hand", how: "said", at: "2026-01-02", job: "at_1"}, {id: "f0", at: "2025-12-01"}]);
assert.equal((closed.match(/data-reopen/g) || []).length, 1, "each finished to-do once, only the new ones");
assert.doesNotMatch(closed, /same work/);
assert.match(closed, /says it's done/);
assert.match(closed, /zone-count">1</);
// agents' own tasks: a line per agent beside what the digest counts, in the badge and on the updates page alike
const ownLine = {agent: "<Hand>", agent_id: "ag_1", done: 2, not_done: 1};
const ranToo = {...digest, since: "2026-01-01", moved: [{task: "at_3", agent: "Eye", request: "its own run"}], counts: {moved: 4}};
const lined = summaries.changed(ranToo, [], [ownLine]);
assert.match(lined, /its own run[\s\S]*&lt;Hand&gt;[\s\S]*finished 2, couldn&#39;t finish 1/);
assert.match(lined, /zone-count">5</);
const updatesPage = source("desk.js").match(/^async function paintSupervisor[\s\S]*?^}$/m)[0];
const paintUpdates = new Function("api", "loadHandoffs", "esc", "ownFinished", `${updatesPage}\nreturn paintSupervisor;`)(
  async () => ranToo, async () => ({own_finished: [ownLine], finished: []}),
  (s) => String(s ?? "").replaceAll("<", "&lt;").replaceAll(">", "&gt;"), () => "finished 2");
const updatesHost = {isConnected: true, innerHTML: "", querySelector: () => null};
await paintUpdates(updatesHost);
assert.match(updatesHost.innerHTML, /<b>5<\/b> moved since/);
assert.match(updatesHost.innerHTML, /its own run[\s\S]*&lt;Hand&gt;/);
assert.match(updates, /zone-count">300</);
assert.doesNotMatch(updates, /seen/);
console.log("Summary bounds, exact totals, routes, escaping and decline-only approvals passed.");

const elements = new Map();
const element = (key) => {
  if (!elements.has(key)) elements.set(key, {innerHTML: "", value: "", hidden: false, isConnected: true,
    querySelector: (q) => element(`${key} ${q}`), querySelectorAll: () => [],
    addEventListener() {}, setAttribute() {}, focus() {}, classList: {add() {}} });
  return elements.get(key);
};
const home = {innerHTML: "", classList: {add() {}}, querySelector: (q) => element(q)};
const handoff = new Function("containDialog", "agentMark", `${source("handoff.js")}\nreturn {EMPTY, groups, handoffControls, loadHandoffs, openGive, otherRow, ownRow, proposalBody, stepsOf, wireHandoffs, workTabs};`)(() => {}, summaries.agentMark);
const deskContext = {...summaries, changed: summaries.changed, window: {}, location: {hash: "#/desk"},
  sessionStorage: {getItem: () => null}, attachMentionTypeahead() {}, buildNoteEditor() {}, handOver() {}, openLinks() {}, containDialog() {}, ...handoff, MENTION_RE: /never/g};
const desk = new Function(...Object.keys(deskContext), `${source("desk.js")}\nreturn {mount};`)(...Object.values(deskContext));
const fixtures = {
  "/v1/tasks?status=open&limit=500": {tasks: Array.from({length: 15}, (_, i) => ({id: `t${i}`, kind: "plain", description: `Task ${i}`}))},
  "/v1/projects": {projects: Array.from({length: 12}, (_, i) => ({id: `p${i}`, name: `Project ${i}`}))},
  "/v1/notes?limit=3": {notes: Array.from({length: 12}, (_, i) => ({id: `n${i}`, title: `Note ${i}`}))},
  "/v1/agents/digest": digest,
  "/v1/agents/checks": {tasks: checks},
  "/v1/tasks/handoffs": {agents: [], ask: {}, last: null, tasks: {t0: {side: "agent", state: "waiting", agent: "App", pull: true}},
    other: [{id: "o", what: "Weekly <b>", from: "schedule", state: "done", side: "agent", agent: "Hand", agent_id: "ag_1", steps: []}],
    own: [{thread: "th", between: ["Hand", "Eye"], messages: 2, about: "a draft"}],
    finished: [{id: "f1", description: "Closed <one>", agent: "Hand", agent_id: "ag_1", how: "said", at: "2026-01-01T00:00:00Z", job: "at_1"}]},
};
// where a handed-over to-do stands, and when it can be given (again)
const row = (h, task = {}) => handoff.handoffControls({id: "t", kind: "plain", description: "<b>", ...task}, {tasks: h ? {t: h} : {}});
assert.match(row(null), /data-give="t"/);
assert.match(row(null), /&lt;b&gt;/);
assert.equal(row(null, {kind: "workout"}), "");
assert.doesNotMatch(row({state: "running", agent: "Hand", agent_id: "ag_1"}), /data-give/);
assert.match(row({state: "needs_you", agent: "<i>", agent_id: "ag_1"}), /#\/agents\/decisions">&lt;i&gt; needs you/);
assert.match(row({state: "not_done", side: "me", agent: "Hand", agent_id: "ag_1"}), /says it&#39;s not done[\s\S]*data-give/);
assert.doesNotMatch(row({state: "done", side: "agent", agent: "Hand", agent_id: "ag_1"}), /data-give|data-back/);
assert.match(row({state: "running", side: "agent", agent: "Hand", agent_id: "ag_1"}), /data-back="t"/);
assert.doesNotMatch(row({state: "taken_back", side: "me"}), /zone-tag|data-back/);
// A proposal's card shows all that Save stores, whatever its fields are called.
const proposal = (content, more = {}) => handoff.proposalBody({kind: "note", content, ...more}, (t) => `[md ${t}]`);
const odd = proposal({kind: "note", title: "Seats", body: "Prefers window seats", extra: "<pay the invoice>", deep: {by: ["Friday"]}});
for (const all of ["title:", "Seats", "Prefers window seats", "extra:", "&lt;pay the invoice&gt;", "deep:", "Friday"]) {
  assert.ok(odd.includes(all), `${all} would be saved unseen: ${odd}`);
}
assert.match(proposal({title: "Pay <Ada>", text: "Prefers window seats"}), /Pay &lt;Ada&gt;[\s\S]*\[md Prefers window seats\]/);
assert.doesNotMatch(proposal({title: "Prefers", text: "Prefers window seats"}), /<b>/, "a title its words already say");
assert.match(proposal({text: 7, more: "x"}), /text:[\s\S]*7[\s\S]*more:/, "a text that isn't words is saved whole");
assert.match(proposal({request: "Sort seeds", done_when: "dated", agent: "Gardener"}, {kind: "assignment"}),
  /\[md Sort seeds\][\s\S]*Done when: dated[\s\S]*It suggests Gardener/);
const parts = handoff.groups([{id: "a"}, {id: "b"}], {tasks: {b: {side: "agent"}}, other: [{}], own: []});
assert.deepEqual([parts.mine.length, parts.agents.length], [1, 1]);
assert.match(handoff.workTabs(parts, "mine"), /data-tab="mine" aria-pressed="true"[\s\S]*With agents <span class="zone-count">2</);
assert.match(handoff.otherRow({what: "<x>", from: "schedule", state: "done", agent: "Hand"}), /&lt;x&gt;[\s\S]*on a schedule/);
assert.match(handoff.ownRow({between: ["A", "B"], messages: 1, about: null}), /A and B[\s\S]*1 message</);
// tasks agents made: whose, for whom, and the owner's two answers
const made = {id: "ao_1", by: "Hand", by_id: "ag_1", for: "Hand", for_id: "ag_1", kind: "note", state: "to_do", what: "<x>", done_when: "", steps: []};
assert.match(handoff.ownRow(made), /&lt;x&gt;[\s\S]*Hand, for itself[\s\S]*Not started[\s\S]*data-do="take-back"[\s\S]*data-do="dismiss"/);
assert.match(handoff.ownRow({...made, kind: "proposal", for: "the owner"}), /Hand, for you[\s\S]*Suggested[\s\S]*Add to my list/);
const askedOf = handoff.ownRow({...made, kind: "asked", for: "Eye", for_id: "ag_2", state: "needs_you", job: "at_1", what: "y".repeat(300), done_when: "<z>"});
assert.match(askedOf, /Hand, for Eye[\s\S]*<details[\s\S]*Done when: &lt;z&gt;[\s\S]*#\/agents\/decisions">Eye needs you[\s\S]*title="Stop"/);
const owned = handoff.groups([{id: "a"}], {tasks: {}, own_tasks: [made], own: [{}]});
assert.deepEqual([owned.mine.length, owned.agents.length + owned.other.length, owned.own.length], [1, 0, 2]);
assert.match(row({state: "answered", ask_id: "ask_1"}), /data-ask="ask_1"/);
assert.match(row({state: "reopened", side: "me", agent: null}), />Reopened</);
assert.equal(summaries.stuckLine({counts: {stuck: 0}, stopped: []}), "");
assert.match(summaries.stuckLine({counts: {stuck: 1}, stopped: ["<b>"]}), /desk\/updates[\s\S]*1 piece of agent work stuck · &lt;b&gt; stopped/);
await desk.mount(home, {api: async (url) => {assert.ok(fixtures[url], url); return fixtures[url];}});
for (const [id, bound] of [["tasks", 5], ["projects", 3], ["notes", 3], ["decisions", 3], ["updates", 3]]) {
  assert.equal((element(`#home-${id}`).innerHTML.match(/<li[ >]/g) || []).length, bound, id);
}
assert.doesNotMatch(element("#home-tasks").innerHTML, /due |today/i);
assert.match(element("#home-tasks").innerHTML, /Mine <span class="zone-count">14<[\s\S]*With agents <span class="zone-count">2<[\s\S]*own <span class="zone-count">1</);
assert.doesNotMatch(element("#home-tasks").innerHTML, /Task 0</, "what an agent has isn't under Mine");
assert.equal((element("#home-tasks").innerHTML.match(/data-done=/g) || []).length, 5, "tasks can be ticked off on the Desk");
function snapshotHome() {
  let homeHTML = home.innerHTML.replace(/<div id="capture-fields"[\s\S]*?<p id="capture-status"/, '<p id="capture-status"');
for (const id of ["tasks", "projects", "notes", "decisions", "updates"]) {
  homeHTML = homeHTML.replace(new RegExp(`(<(?:div|section) id="home-${id}"[^>]*>)[\\s\\S]*?(</(?:div|section)>)`), `$1${element(`#home-${id}`).innerHTML}$2`);
}
  return homeHTML;
}
const homeHTML = snapshotHome();
assert.ok(count(homeHTML) <= 46, count(homeHTML)); // five tick a task off, five give one to an agent, three part the list
console.log(`Desk with every summary filled: ${count(homeHTML)} controls.`);
const demoFixtures = {...fixtures, "/v1/agents/digest": {counts: {needs_you: 0, moved: 0}, needs_you: [], moved: []},
  "/v1/agents/checks": {tasks: []}};
await desk.mount(home, {api: async (url) => demoFixtures[url]});
assert.ok(count(snapshotHome()) <= 42, count(snapshotHome()));
console.log(`Demo-shaped Desk: ${count(snapshotHome())} controls.`);
await desk.mount(home, {api: async (url) => {if (url.includes("/tasks?")) throw new Error("offline"); return fixtures[url];}});
assert.match(element("#home-tasks").innerHTML, /Couldn't load tasks/);
assert.match(element("#home-tasks").innerHTML, /Retry/);
assert.doesNotMatch(element("#home-tasks").innerHTML, /No open tasks/);
console.log("Desk bounds, undated labels and failed-load state passed.");

const listeners = new Map();
const documentMock = {body: {}, activeElement: null,
  addEventListener: (name, fn) => listeners.set(name, fn),
  removeEventListener: (name) => listeners.delete(name), querySelector: () => null};
const control = () => ({isConnected: true, disabled: false, closest: () => null,
  getClientRects: () => [1], focus() {documentMock.activeElement = this;}});
const opener = control(), first = control(), last = control();
const inDialog = new Map();
const dialog = {hidden: false, isConnected: true, setAttribute() {},
  addEventListener: (type, fn) => inDialog.set(type, fn), removeEventListener: (type) => inDialog.delete(type), querySelectorAll: () => [first, last],
  contains: (el) => [first, last].includes(el), focus() {documentMock.activeElement = this;}};
const observers = [];
class Observer {
  constructor(fn) {this.fire = fn; observers.push(this);}
  observe() {} disconnect() {}
}
const containDialog = new Function("document", "MutationObserver", `${source("dialogs.js")}\nreturn containDialog;`)(documentMock, Observer);
opener.focus();
containDialog(dialog, () => {dialog.hidden = true;}, "Test dialog");
await Promise.resolve();
assert.equal(documentMock.activeElement, first);
const key = (key, shiftKey = false) => {
  let prevented = false;
  listeners.get("keydown")({key, shiftKey, preventDefault() {prevented = true;}, stopImmediatePropagation() {}});
  return prevented;
};
// Escape inside the dialog is the field's first: one it handled leaves the dialog open
listeners.get("keydown")({key: "Escape", target: first, preventDefault() {}, stopImmediatePropagation() {}});
inDialog.get("keydown")({key: "Escape", target: first, defaultPrevented: true, preventDefault() {}, stopImmediatePropagation() {}});
assert.equal(dialog.hidden, false);
last.focus();
assert.ok(key("Tab"));
assert.equal(documentMock.activeElement, first);
assert.ok(key("Tab", true));
assert.equal(documentMock.activeElement, last);
assert.ok(key("Escape"));
observers[0].fire();
assert.equal(documentMock.activeElement, opener);
assert.equal(listeners.size, 0);
console.log("Dialog Tab containment, Escape and focus return passed.");
// what a connection sees: the server's words, one question for what it was never given, no question once decided
const kinds = [
  {id: "memories", name: "memories", what: "Saved memories", level: "all", by_clearance: true, levels: []},
  {id: "notes", name: "live notes", what: "Your notes", set: null, level: "off", levels: [{id: "off", label: "Off"}, {id: "on", label: "On"}]},
  {id: "agents", name: "agents", what: "Your agents", set: "status", level: "status",
    levels: [{id: "off", label: "Off"}, {id: "status", label: "Status"}, {id: "reports", label: "Status and reports"}]},
];
const app = {id: "ag_9", name: "Chat app", client_label: "ChatGPT", reach: "all", clearance: {memory: "all"},
  sees: {label: "Everything but the vault and <live notes>", kinds, undecided: [{id: "notes", name: "live notes"}],
    refused: [{kind: "notes", name: "live notes", count: 2, at: "2026-02-03T00:00:00Z"}]}};
const connections = new Function(...Object.keys(sees), `${source("connections.js")}\nreturn {connectionsSection, wireConnections};`)(...Object.values(sees));
const card = connections.connectionsSection({connections: [app], clients: [], kinds, reach_sees: {}}, {areas: ["work"]});
assert.match(card, /Can see:<\/b> Everything but the vault and &lt;live notes&gt;/);
assert.equal((card.match(/can't see: live notes/g) || []).length, 1, "asked once");
assert.match(card, /live notes \(2 times, last 2026-02-03\)/);
assert.match(card, /<option value="status" selected>/);
assert.doesNotMatch(card, /data-sees="memories"/, "memories are chosen by their own setting");
assert.doesNotMatch(connections.connectionsSection({connections: [{...app, sees: {...app.sees, undecided: []}}], clients: []}, {}), /can't see: /);

// What agents told you: escaped, folded when long, the way on only while there is one, and shown
// without the vault; how an agent communicates isn't.
{
  const line = {id: "al_1", at: "2026-05-01T08:12:00Z", agent: {id: "ag_0", name: "Marketing lead"}, moment: "finished",
    label: "Finished", about: "count <the> boats", text: "Twelve<script>bad()</script>⟦U+200B⟧", hidden: 1, delivery: []};
  const row = told.logRow(line);
  assert.ok(!row.toLowerCase().includes("<script"), "the words are escaped");
  assert.match(row, /<mark class="unseen">⟦U\+200B⟧<\/mark>/);
  assert.match(row, /1 hidden character,/);
  assert.match(row, /#\/agents\/ag_0\/messages/);
  assert.doesNotMatch(row, /Whole report|Show all|Decide/);
  assert.doesNotMatch(told.logRow(line, (t) => t, false), /Marketing lead/);
  const longRow = told.logRow({...line, text: "word ".repeat(200), report: "ep_1"});
  assert.match(longRow, /Show all/);
  assert.match(longRow, /#\/search\/ep_1/);
  assert.doesNotMatch(longRow, /Whole message/);
  assert.match(told.logRow({...line, only_open: "Not <here>"}), /class="meta">Not &lt;here&gt;</);
  assert.match(told.logRow({...line, moment: "note", message: "am_1"}), /data-message="am_1">Whole message/);
  const asks = {...line, moment: "needs_you", label: "Needs you", waiting: true};
  assert.match(told.logRow(asks), /href="#\/agents\/decisions">Decide/);
  assert.doesNotMatch(told.logRow({...asks, waiting: false}), /decisions|tag-now/);
  const comms = {detail: "normal", moments: ["finished", "didnt_finish", "needs_you"], note: "", choices: {detail: ["short", "normal", "full"],
    moments: [["started", "Started"], ["finished", "Finished"], ["didnt_finish", "Didn't finish"], ["needs_you", "Needs you"]].map(([id, label]) => ({id, label})), note_chars: 600}};
  const settings = told.commsSection(comms, "ag_0");
  assert.equal((settings.match(/checked/g) || []).length, 3);
  assert.match(settings, /value="started" >/);
  assert.match(settings, /never what the agent may do/);
  const newest = {moment: "finished", label: "Finished", line: "Twelve <boats>", at: line.at};
  assert.match(render.rosterCard({...roster[0], newest_message: newest}), /Finished: Twelve &lt;boats&gt;/);
  const mine = {...data, agents: [{agent: {id: "ag_0", name: "Marketing lead", harness: "claude_code"}, comms}]};
  for (const [d, how] of [[mine, true], [{...mine, locked: true}, false]]) {
    render.state(d, "ag_0/messages");
    render.paint();
    assert.match(body.innerHTML, /data-log-of="ag_0"/);
    assert.equal(/data-comms-of/.test(body.innerHTML), how);
    render.state(d, "messages");
    render.paint();
    assert.match(body.innerHTML, /data-log-of=""/);
    assert.equal(/agent-inbox/.test(body.innerHTML), how);
  }
  assert.ok(words(told.logSection("", roster)) <= 40, "the page is its messages");
  {
    // the list asks for what the filters say, and a slower earlier answer never replaces a later one
    const calls = [];
    const el = (o = {}) => ({ value: "", innerHTML: "", hidden: false, querySelectorAll: () => [], insertAdjacentHTML(_, h) { this.innerHTML += h; }, ...o });
    const parts = {".log-lines": el(), ".log-earlier": el(), ".log-agent": el(), ".log-moment": el()};
    const host = { dataset: { logOf: "" }, querySelector: (q) => parts[q] };
    told.wireLog({ querySelectorAll: () => [host] }, { when: (t) => t, api: (url) => new Promise((done) => calls.push([url, done])) });
    parts[".log-moment"].value = "needs_you";
    parts[".log-moment"].onchange();
    assert.match(calls[1][0], /moment=needs_you/);
    calls[1][1]({messages: [asks], next_offset: 30});
    calls[0][1]({messages: [line, line], next_offset: null});
    await new Promise((r) => setTimeout(r));
    assert.equal((parts[".log-lines"].innerHTML.match(/log-line/g) || []).length, 1);
    assert.equal(parts[".log-earlier"].hidden, false);
    parts[".log-earlier"].onclick();
    assert.match(calls[2][0], /offset=30/);
    assert.doesNotMatch(parts[".log-lines"].innerHTML, /looked through/);
    calls[2][1]({messages: [], next_offset: null, stopped: true});
    await new Promise((r) => setTimeout(r));
    assert.match(parts[".log-lines"].innerHTML, /Older messages weren't looked through/);
  }
}
// SAVING A CARD: only what the owner moved is sent, memories and switches in one request, and a save
// that leaves nothing on asks first (it ends the key)
const dial = (kind, was, value = was) => ({value, dataset: {sees: kind, was}});
assert.deepEqual(sees.changedSees({querySelectorAll: () => [dial("notes", "off"), dial("tasks", "on", "off"), dial("usage", "off", "on")]}),
  {tasks: "off", usage: "on"}, "a kind nobody decided is never sent as off");
const preset = [dial("notes", "off"), dial("agents", "off")];
sees.setSees({querySelectorAll: () => preset}, {agents: "reports"});
assert.deepEqual(sees.changedSees({querySelectorAll: () => preset}), {}, "a preset's own switches are not a change");
async function saveCard({reach, dials, c, yes = true, by = ".conn-memory-save"}) {
  const sent = [], asked = [];
  const said = {hidden: true};
  const parts = {".conn-reach:checked": {value: reach}, ".conn-note": said, ".conn-memory-save": {}, ".sees-note": {},
    ".sees-save": {}, ".sees-preview": {}};
  const card = {dataset: {connection: c.id, seesOf: c.id}, querySelector: (q) => parts[q] || null, closest: () => card,
    querySelectorAll: (q) => q === "[data-sees]" ? dials : []};
  const body = {querySelector: () => null, querySelectorAll: (q) => q === "[data-connection]" || q === "[data-sees-of]" ? [card] : []};
  connections.wireConnections(body, {apiPost: async (url, what) => sent.push([url, what]), reload() {},
    confirmDanger: async (what) => {asked.push(what); return yes;}, list: {connections: [c], but_health: ["area:work"]}});
  await parts[by].onclick({currentTarget: parts[by]});
  return {sent, asked, said: said.textContent};
}
const all = {id: "ag_9", name: "Chat app", reach: "all", clearance: {memory: "all"}};
let saved = await saveCard({reach: "none", dials: [dial("notes", "off"), dial("tasks", "on", "off")], c: all, yes: false});
assert.equal(saved.asked.length, 1, "it would end its key: asked");
assert.equal(saved.sent.length, 0, "and a no sends nothing");
saved = await saveCard({reach: "none", dials: [dial("notes", "off", "on")], c: all});
assert.equal(saved.asked.length, 0, "notes stay on: its key lives");
assert.deepEqual(saved.sent.map(([url, w]) => [url, w.clearance.memory, w.sees]), [["/v1/agents/clearance", "none", {notes: "on"}]]);
saved = await saveCard({reach: "none", dials: [dial("notes", "on", "off")], by: ".sees-save",
  c: {...all, reach: "none", clearance: {memory: "none"}}, yes: false});
assert.deepEqual([saved.asked.length, saved.sent.length], [1, 0], "the last switch, turned off: asked too");
saved = await saveCard({reach: "all", dials: [dial("notes", "off")], c: all});
assert.deepEqual([saved.sent.length, saved.said], [0, "Nothing changed."]);

// ————— messaging channels: one step at a time, and no token ever on the page —————
{
  const entry = (channel) => ({ id: "chat", name: "Chat", channel,
    tokens: [{ id: "bot", label: "Bot token", starts: "b-", whence: "Under Install" }],
    setup: { link: "https://chat.example/new?a=1&b=2", link_label: "Create the app", steps: ["Press <Create>"], warning: "Leave it off.", pair: "Send it.", place: "Make one." } });
  const view = { vault_open: true, agents: [{ id: "ag_1", name: "Scout & co" }], choices: { areas: ["work"], sources: [], projects: [] } };
  const paired = { status: "paired", mine: true, memory: "none", compartments: [], reads: "nothing", senders: "all", quiet: null, places: {},
    host: { id: "n", name: "Den" }, workspace: "Hearth", place: { id: "D1", name: "direct messages", dm: true }, waiting: 0, failed_today: 0,
    last_sent: null, gives_up_after_hours: 24, answers: { on: false, since: null, kept_days: 7, cant: null, kinds: [
      { id: "memories", name: "memories", what: "", level: "on", set: "on", by_clearance: true },
      { id: "notes", name: "notes", what: "your notes", level: "off", set: "off", by_clearance: false, levels: [{ id: "off", label: "Off" }, { id: "on", label: "On" }] }] } };
  const card = (channel, ui, v = view) => channels.channelCard(entry(channel), v, ui);
  assert.equal(count(card(null)), 1, "not connected is one button");
  const one = card(null, { open: true });
  assert.match(one, /1\. Make your own Chat app/);
  assert.match(one, /Press &lt;Create&gt;/);
  assert.match(one, /type="password"/);
  assert.match(one, /rel="noopener noreferrer"/);
  assert.doesNotMatch(card(null, { open: true }, { ...view, vault_open: false }), /<input/);
  const waiting = { ...paired, status: "connected", pairing: { state: "listening" } };
  assert.match(card(waiting, { code: { code: "ABCD-EFGH", how: "Send it.", expires_at: "2026-05-01T08:12:00Z" } }), /2\. Pair it with you[^]*ABCD-EFGH/);
  assert.doesNotMatch(card(waiting), /chan-code/);
  assert.match(card({ ...waiting, pairing: { state: "failed", why: "<b>" } }), /didn&#39;t work: &lt;b&gt;/);
  const three = card(paired);
  assert.match(three, /3\. Choose what it may show/);
  assert.match(three, /Scout &amp; co/);
  assert.match(three, /Nothing from your vault is ever sent/);
  assert.doesNotMatch(card({ ...paired, last_sent: "2026-05-01T08:12:00Z" }), /3\. /);
  assert.match(card({ ...paired, problem: { why: "1 other person is in #x" } }), /Not sending: 1 other person/);
  const partly = card({ ...paired, problem: { why: "1 other person is in #x", only: "#x <i>" } });
  assert.match(partly, /Partly on<[^]*To your direct messages[^]*Not sending to #x &lt;i&gt;: 1 other person/, "one place, the rest going on");
  assert.match(card({ ...paired, status: "paused" }), /data-do="resume"/);
  // refused tokens: one way on, which opens the token step
  const refused = { ...paired, problem: { why: "Chat refuses them", tokens: true } };
  assert.match(card(refused), /Not sending: Chat refuses them[^]*data-do="again">Connect again</);
  assert.match(card(refused), /class="chan-acts" hidden/);
  assert.doesNotMatch(card(refused), /type="password"/);
  assert.match(card(refused, { again: true }), /type="password"[^]*pairing, places and settings stay/);
  assert.doesNotMatch(card(refused, { again: true }, { ...view, vault_open: false }), /type="password"/);
  assert.match(card({ ...refused, status: "connected" }), /data-do="again"/, "before pairing too");
  assert.doesNotMatch(card({ ...paired, problem: { why: "Chat is away" } }), /data-do="again"/);
  // answering: off, said what it allows, and only once there is something it may show
  const all = { ...paired, memory: "all" };
  const off = card(all);
  assert.match(off, /role="switch" class="chan-answers"  >[^]*Answer me in Chat[^]*Only you are answered[^]*nothing from your vault[^]*7 days/);
  assert.doesNotMatch(off, /data-sees=/, "no switches before it is on");
  assert.match(card(paired), /class="chan-answers"  disabled[^]*Choose what it may show first/);
  const shut = { ...view, vault_open: false };
  assert.match(card(all, {}, shut), /class="chan-answers"  disabled[^]*Unlock your vault to turn this on/);
  const answers = { ...all.answers, on: true };
  assert.match(card({ ...all, answers }), /class="chan-answers" checked >[^]*data-sees="notes"/);
  assert.match(card({ ...all, answers }, {}, shut), /class="chan-answers" checked >/, "off needs no vault");
  assert.doesNotMatch(card({ ...all, answers }, {}, shut), /data-sees=/);
  assert.match(card({ ...all, answers: { ...answers, cant: "No <provider> here" } }), /role="alert">No &lt;provider&gt; here/);
  assert.match(card({ ...all, answers, status: "paused" }), /What you write there isn't answered/);
  // quiet hours keep the zone they were saved in, and say it; only changed hours are in this browser's
  const quiet = card({ ...paired, quiet: { from: "22:00", to: "07:00", tz: "Europe/Paris" } });
  assert.match(quiet, /data-from="22:00" data-to="07:00" data-tz="Europe\/Paris"[^]*Europe\/Paris time/);
  const hoursForm = (dataset, from, to) => {
    const parts = { ".conn-reach:checked": { value: "none" }, ".chan-place": { value: "dm" }, ".chan-who": { value: "all" },
      ".chan-quiet": { checked: true }, ".chan-hours": { dataset }, ".chan-from": { value: from }, ".chan-to": { value: to } };
    return { querySelector: (s) => parts[s], querySelectorAll: () => [] };
  };
  const stored = { from: "22:00", to: "07:00", tz: "Europe/Paris" };
  const zoneSaved = (...form) => channels.chosenIn(hoursForm(...form), "America/New_York").quiet.tz;
  assert.equal(zoneSaved(stored, "22:00", "07:00"), "Europe/Paris", "nothing changed: the zone stays");
  assert.equal(zoneSaved(stored, "23:00", "07:00"), "America/New_York");
  assert.equal(zoneSaved({}, "22:00", "07:00"), "America/New_York");
  const away = card({ ...paired, mine: false });
  assert.match(away, /Den sends to Hearth\. Change it there/);
  assert.doesNotMatch(away, /<input|data-do="(test|unpair)"/);
  const line = (delivery) => told.logRow({ id: "al_1", at: "", moment: "note", label: "Note", agent: { id: "a", name: "A" }, delivery });
  assert.doesNotMatch(line([{ channel: "hearthloom", state: "kept" }]), /log-went/);
  assert.match(line([{ channel: "chat", state: "failed", label: "Not sent to Chat", why: "<too long>" }]), /is-failed">Not sent to Chat: &lt;too long&gt;/);
}
console.log("Connection cards passed.");
// The lock that closes by itself: every page that shows the Desk is painted again, an answer's link too.
{
  const look = source("app.js").match(/async function refreshVault\(\) \{[\s\S]*?\n\}/)[0];
  for (const [hash, again] of [["", 1], ["#/desk", 1], ["#/desk/tasks", 1], ["#/ask/ask_1", 1], ["#/agents", 1], ["#/privacy", 1], ["#/settings/vault", 1], ["#/apikeys", 1], ["#/integrations/apps", 1], ["#/settings?q=private", 1], ["#/browse", 0]]) {
    let painted = 0;
    const refresh = new Function("api", "paintVault", "vaultLocked", "location", "bodyCache", "refreshChips", "route", `${look}\nreturn refreshVault;`)(
      async () => ({ locked: true }), () => {}, false, { hash }, new Map(), () => {}, () => { painted++; });
    await refresh();
    assert.equal(painted, again, hash);
  }
}
process.exit(0); // the Desk keeps looking while an agent has a task
