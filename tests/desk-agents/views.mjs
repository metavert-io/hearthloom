// Offline rendering checks: no browser, Hearthloom node, socket or external dependency.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const assets = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../crates/hearthloom-daemon/assets");
const { esc, linked, marked, plain, report } = await import(pathToFileURL(path.join(assets, "words.js")).href);
const source = (name) => fs.readFileSync(path.join(assets, name), "utf8")
  .replace(/^import .*?;\n/gms, "").replace(/^export /gm, "");
const summaries = new Function("esc", "linked", "marked", `${source("supervision.js")}\nreturn {decisions, jobCard, changed, stuckLine, ownerChecks, decisionLine, preview, loadError, zoneHead, agentMark, noteMark};`)(esc, linked, marked);
const sees = new Function(`${source("sees.js")}\nreturn {anySees, changedSees, endsItsKey, seesSection, seesSwitches, setSees, wireSees};`)();
// the vault's lock as the page sees it: `turn` is a change of it
const vault = { epoch: 0, watchers: [], vaultEpoch: () => vault.epoch, watchVault: (_, change) => vault.watchers.push(change),
  turn: (locked) => { vault.epoch++; vault.watchers.forEach((change) => change({ locked })); } };
const told = new Function("esc", "linked", "marked", "plain", "report", "loadError", "vaultEpoch", "watchVault", `${source("messages.js")}
  return {commsSection, logRow, logSection, newestLine, placeRows, placeSection, wireComms, wireLog, wirePlaces};`)(esc, linked, marked, plain, report, summaries.loadError, vault.vaultEpoch, vault.watchVault);
const memory = new Function("esc", "marked", "loadError", "vaultEpoch", "watchVault", `${source("agent-memory.js")}
  return {leftOf, memoryBody, memoryRows, memorySection, toldLine, wireMemory};`)(esc, marked, summaries.loadError, vault.vaultEpoch, vault.watchVault);
const work = new Function("esc", "linked", "marked", "plain", "report", "toldLine", "logRow", `${source("agent-tasks.js")}
  return {dayOf, lasted, readFrom, reportBody, taskParts, taskRow, taskRows, tasksSection, turnTo};`)(esc, linked, marked, plain, report, memory.toldLine, told.logRow);
const channels = new Function("changedSees", "seesSwitches", `${source("channels.js")}\nreturn {channelCard, chosenIn, zoneOf};`)(sees.changedSees, sees.seesSwitches);
const body = { isConnected: true, innerHTML: "", querySelector: () => null, querySelectorAll: () => [] };
const target = { innerHTML: "", classList: { add() {} }, querySelector: () => body };
const configuration = new Function("loadError", `${source("configuration.js")}\nreturn { disclosure, wireDirty, directoryRows, escape };`)(summaries.loadError);
const access = new Function("esc", `${source("agent-access.js")}\nreturn { accessSummary, actionSummary, effectiveRules, retainGroups, restoreGroups };`)(configuration.escape);
const shownTasks = []; // what the page asked the tasks' own part to show
const context = { ...summaries, ...configuration, ...access, esc, linked, marked, focusHeading() {},
  tasksSection: work.tasksSection, turnTo: () => false, wireTasks: (_, task) => shownTasks.push(task), seesSection: sees.seesSection, wireSees() {},
  commsSection: told.commsSection, logSection: told.logSection, newestLine: told.newestLine, wireComms() {}, wireLog() {},
  placeSection: told.placeSection, wirePlaces() {},
  memorySection: memory.memorySection, wireMemory() {}, connectionsSection: () => "", wireConnections() {},
  drawJobs: (_, draw) => draw(), location: { hash: "#/agents" }, CSS: { escape: (s) => s } };
// Give the renderer its DOM host without adding a production test export.
const render = new Function(...Object.keys(context), "argumentsTarget", `${source("agents.js")}
  return {approvalRows, rosterCard, agentCard, paint, mount,
    state: (d, p = "") => { data = d; routePath = p; view = argumentsTarget; ui.openAgent = p.split("/")[0]; }};`)(...Object.values(context), target);
const count = (html) => (html.match(/<(?:button|input|select|textarea|a|summary)\b/g) || []).length;
const words = (html) => html.split(/<[^>]*>/).join(" ").trim().split(/\s+/).length;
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
for (const route of ["decisions", "decisions/25/50", "schedules", "messages", "runs", "recipes", "connections", "rules", "add", "ag_0/work", "ag_0/tasks", "ag_0/tasks/at_1", "ag_0/results", "ag_0/messages", "ag_0/memory"]) {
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
// an address in what was asked is a link, one in what an agent wants to do never is
assert.doesNotMatch(render.approvalRows([{ id: "a", kind: "tool", summary: "curl example.com/x", input_shown: [{field: "command", text: "curl https://example.com/x"}] }]), /href/);
assert.equal(render.approvalRows([{ id: "a", kind: "dispatch", summary: "Hand: read example.com/x", request: "read example.com/x", brief: "read https://example.com/x" }])
  .match(/href="https:\/\/example\.com\/x"/g).length, 3);
// and there is no yes to what the vault hides
const hides = render.approvalRows([{ id: "a", kind: "dispatch", summary: "Hand", request: "x", brief: null, brief_closed: true }]);
assert.match(hides, /Unlock the vault to read all[^]*data-yes="0"/);
assert.doesNotMatch(hides, /data-yes="1"/);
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
// a task somebody suggests for an agent: who, what in quotes, who says so, that nothing runs, and the answers
const job = {kind: "job", id: "ao_1", agent: "Marketing lead", agent_id: "ag_0", cannot: null, from: "Chat <app>",
  what: "Write <b>three</b> posts\u202e, see https://example.com/a", has_note: true, link: "#/agents/decisions"};
const jobCard = summaries.jobCard(job);
assert.match(jobCard, /<b>Marketing lead<\/b> <q>Write &lt;b&gt;three&lt;\/b&gt; posts<mark class="unseen">⟦U\+202E⟧<\/mark>, see <a class="web-link" href="https:\/\/example\.com\/a"/);
assert.match(jobCard, /Suggested by Chat &lt;app&gt;\. Nothing has started\.<\/p>/);
assert.deepEqual([...jobCard.matchAll(/data-act="(\w+)"/g)].map((m) => m[1]), ["start", "change", "dismiss", "read"]);
assert.match(jobCard, />Start…</, "its instructions are read first");
assert.match(summaries.jobCard({...job, has_note: false}), />Start</);
assert.doesNotMatch(summaries.jobCard({...job, has_note: false}), /data-act="read"/);
assert.match(summaries.jobCard({...job, in_vault: true, note_left: "Its <note> stays."}), /Nothing has started\. Its &lt;note&gt; stays\.<\/p>/);
for (const [odd, says] of [[{agent: "Gard<en>er", agent_id: null}, /No agent yet<[\s\S]*You have no agent called “Gard&lt;en&gt;er”/],
  [{agent: "", agent_id: null}, /It names no agent/], [{cannot: "Stopped. Start it again."}, /<b>Marketing lead<[\s\S]*Stopped\. Start it again\./]]) {
  const html = summaries.jobCard({...job, ...odd});
  assert.match(html, says);
  assert.match(html, /data-act="change"[\s\S]*>Choose an agent</);
  assert.doesNotMatch(html, /data-act="start"/);
}
const withJobs = {...digest, counts: {needs_you: 114, moved: 300}, needs_you: [job, {...job, id: "ao_2"}, ...digest.needs_you]};
assert.match(summaries.decisions(withJobs, checks), /zone-count">115<[\s\S]*data-job="ao_1"[\s\S]*data-job="ao_2"[\s\S]*decision-row/);
assert.equal((summaries.decisions(withJobs, checks).match(/<li[ >]/g) || []).length, 3);
// approvals come first, and don't hide it
const after = summaries.decisions({...withJobs, needs_you: [...digest.needs_you, job, {...job, id: "ao_2"}]}, checks);
assert.deepEqual([...after.matchAll(/<li><a class="(decision-row)|data-job="(\w+)"/g)].map((m) => m[1] || m[2]), ["decision-row", "decision-row", "ao_1"]);
assert.equal(summaries.decisionLine(job), `Chat <app> suggests work for Marketing lead: ${job.what}`);
render.state({...data, jobs: [job]}, "decisions");
render.paint();
assert.match(body.innerHTML, /<h3>Suggested tasks<\/h3>[\s\S]*data-job="ao_1"[\s\S]*Action approvals/);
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
    contains: () => false, addEventListener() {}, setAttribute() {}, focus() {}, classList: {add() {}} });
  return elements.get(key);
};
const home = {innerHTML: "", classList: {add() {}}, querySelector: (q) => element(q)};
const handoff = new Function("containDialog", "agentMark", "esc", "linked", "marked", "vaultEpoch", "document", `${source("handoff.js")}\nreturn {drawJobs, jobNote, startedSays, EMPTY, groups, handoffControls, loadHandoffs, openGive, otherRow, ownRow, proposalBody, proposedNote, stepsOf, wireHandoffs, workTabs};`)(() => {}, summaries.agentMark, esc, linked, marked, vault.vaultEpoch, {activeElement: null});
// the notes page's own code, with a server, a clock and a page that are only played
const server = {answer: null, asked: []}, clock = [], pageEvents = {};
const tick = async () => { for (const t of clock.splice(0)) t.fire(); await new Promise((r) => setTimeout(r)); };
const notes = new Function("loadError", "watchVault", "esc", "linked", "marked", "report", "window", "document", "fetch", "setTimeout", "clearTimeout",
  `${source("notes.js")}\nreturn {MENTION_RE, ownWords, taskDraft, taskLine, taskNote};`)(
  summaries.loadError, vault.watchVault, esc, linked, marked, report,
  {addEventListener: (type, fn) => { pageEvents[type] = fn; }}, {addEventListener() {}},
  async (url, init) => {
    const body = init && JSON.parse(init.body);
    server.asked.push(body ? body.note : "read");
    const [status, said] = await server.answer(body, init);
    return {ok: status === 200, status, statusText: "", json: async () => said};
  },
  (fire) => { const t = {fire}; clock.push(t); return t; }, (t) => { if (clock.includes(t)) clock.splice(clock.indexOf(t), 1); });
const deskContext = {...summaries, esc, linked, taskDraft: notes.taskDraft, taskLine: notes.taskLine, taskNote: notes.taskNote, watchVault: vault.watchVault, changed: summaries.changed, window: {}, location: {hash: "#/desk"},
  sessionStorage: {getItem: () => null}, attachMentionTypeahead() {}, buildNoteEditor() {}, handOver() {}, openLinks() {}, containDialog() {}, ...handoff, MENTION_RE: notes.MENTION_RE};
const desk = new Function(...Object.keys(deskContext), `${source("desk.js")}\nreturn {addedSays, draftAdded, keepDraft, lineOf, mount, openButton, suggestDraft, tooLong, wireAdding};`)(...Object.values(deskContext));
const fixtures = {
  "/v1/tasks?status=open&limit=500": {tasks: Array.from({length: 15}, (_, i) => ({id: `t${i}`, kind: "plain", description: `Task ${i}\nsecret rest`, line: `Task ${i}`, note: i === 2 ? {state: "here", id: "n"} : i === 3 ? {state: "vault"} : null}))},
  "/v1/projects": {projects: Array.from({length: 12}, (_, i) => ({id: `p${i}`, name: `Project ${i}`}))},
  "/v1/notes?limit=3&tasks=no": {notes: Array.from({length: 12}, (_, i) => ({id: `n${i}`, title: `Note ${i}`}))},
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
assert.match(proposal({title: "Pay <Ada>", text: "Prefers window seats"}), /Pay &lt;Ada&gt;[\s\S]*>Prefers window seats</);
assert.doesNotMatch(proposal({title: "Prefers", text: "Prefers window seats"}), /<b>/, "a title its words already say");
assert.match(proposal({text: 7, more: "x"}), /text:[\s\S]*7[\s\S]*more:/, "a text that isn't words is saved whole");
assert.match(proposal({text: "Fix it", note: "Start <here>"}), />Fix it<[\s\S]*>Start &lt;here&gt;</, "its note is saved too");
// as it was written, with what can't be seen and where a link goes: only Hearthloom's own pages are drawn
const tricky = "# Read [the plan](https://example.com/x)\u202E <!-- and pay -->";
for (const content of [tricky, {text: tricky}, {text: "x", note: tricky}, {title: tricky, text: "x"}, {body: tricky}]) {
  const shown = proposal(content);
  assert.match(shown, /# Read \[the plan\][\s\S]*⟦U\+202E⟧[\s\S]*&lt;!-- and pay --&gt;/);
  assert.doesNotMatch(shown, /\[md /);
}
const page = {kind: "topic_page", content: {title: "What I know about Ada", text: "**Ada**"}};
assert.match(handoff.proposalBody({...page, actor: "agent:consolidation"}, (t) => `[md ${t}]`), /\[md \*\*Ada\*\*\]/);
assert.doesNotMatch(handoff.proposalBody({...page, actor: "agent:key:chat"}, (t) => `[md ${t}]`), /\[md /);
// a proposed memory's note in the dialog: whose it is, all of it, and what the route is told of it
{
  const tick = {checked: true}, at = {innerHTML: "", querySelector: () => tick};
  const told = handoff.proposedNote(at, "Start <here>", "agent:key:<chat>");
  assert.match(at.innerHTML, /Send its note too[\s\S]*Written by agent:key:&lt;chat&gt;, not by you[\s\S]*Start &lt;here&gt;/);
  assert.deepEqual(told({state: "here", id: "nt_1", version: 2, text: "x"}), {id: "nt_1", version: 2, text: "Start <here>"});
  assert.equal(told({state: "vault"}), true, "the server says it stays");
  tick.checked = false;
  assert.equal(told({id: "nt_1", version: 2}), false);
}
// what came of giving a suggested task, as the server says it
const job_ = (status) => ({task: {id: "at_1", status}});
for (const [made, says] of [[job_("queued"), /^Hand has it\.$/], [job_("proposed"), /OK before it starts/], [job_("refused"), /nothing started\. The task is on your list/],
  [{waiting: true}, /next time it looks/], [{choosing: true}, /AI is choosing/], [{...job_("queued"), note_left: "Its note wasn't sent."}, /^Hand has it\. Its note wasn't sent\.$/]]) {
  assert.match(handoff.startedSays("Hand", made), says);
}
// its note in the dialog: one that stays in the vault can't be changed there
for (const [more, edits] of [[{}, true], [{note_left: "It <stays>."}, false]]) {
  const at = {innerHTML: "", querySelector: (q) => (q === ".job-edit" ? {} : null)};
  assert.equal(handoff.jobNote(at, {from: "Chat", note: "Start here", ...more})(), undefined, "as it was written");
  assert.equal(/job-edit/.test(at.innerHTML), edits);
  assert.equal(/Start here/.test(at.innerHTML), edits);
  assert.equal(/It &lt;stays&gt;\. Put what it needs in the words above\./.test(at.innerHTML), !edits);
}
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
// a list shows the line, and a mark on the ones with a note
assert.doesNotMatch(element("#home-tasks").innerHTML, /secret rest/);
assert.match(element("#home-tasks").innerHTML, /Task 2<[\s\S]*?, has a note<[\s\S]*Task 3<[\s\S]*?, has a note in your vault</);
assert.equal((element("#home-tasks").innerHTML.match(/has a note/g) || []).length, 2);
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
// three suggested tasks at once: four controls each, and the link in its line
const filled = {...fixtures, "/v1/agents/digest": {...digest, needs_you: [1, 2, 3].map((i) => ({...job, id: `ao_${i}`}))}};
await desk.mount(home, {api: async (url) => filled[url]});
assert.ok(count(snapshotHome()) <= 57, count(snapshotHome()));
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

// A task's line and its own note: escaped, with their links
{
  assert.equal(notes.taskLine('say "hi" <b> @[person:Ada & co]'), 'say &quot;hi&quot; &lt;b&gt; <a class="mention" href="#/entity/Ada%20%26%20co">@Ada &amp; co</a>');
  assert.match(notes.taskLine("see https://example.com/?a=1&b=2"), /href="https:\/\/example\.com\/\?a=1&amp;b=2"/);
  const own = report("See [[Spring <plan>]] and @[Ada], ![a\"b](/notes-media/a.png) ![x](https://example.com/x.png)", notes.ownWords);
  assert.match(own, /class="wikilink" href="#" data-title="Spring &lt;plan&gt;"/);
  assert.match(own, /#\/entity\/Ada/);
  assert.match(own, /src="\/notes-media\/a\.png" alt="a&quot;b"/);
  assert.equal((own.match(/<img/g) || []).length, 1, "a picture from elsewhere isn't fetched");
  assert.doesNotMatch(report("[[Spring plan]] ![a](/notes-media/a.png)"), /wikilink|<img/, "somebody else's words open nothing here");
  assert.match(desk.openButton({line: 'Order "two" @[Ada]', note: null}), /note-mark none"[\s\S]*aria-label="Open: Order &quot;two&quot; @Ada"/);
  assert.equal(desk.lineOf({description: "old words", line: "New"}), "New");
  assert.ok(!desk.tooLong("x".repeat(120) + " #home #today"));
  assert.ok(desk.tooLong("x".repeat(121)));
  assert.match(desk.addedSays({id: "a", split: true}), /Task added\. The rest is in its note\.[\s\S]*#\/desk\/tasks\/a[\s\S]*Open task/);
  assert.doesNotMatch(desk.addedSays({id: "a"}), /its note/);
}
// The form that adds a task: nothing typed in it is lost, or saved with another task's words
{
  const field = () => ({value: "", heard: {}, addEventListener(type, fn) { (this.heard[type] ||= []).push(fn); }});
  const open = () => {
    const f = {line: field(), note: field(), hint: {textContent: ""}, showNote() {}, plain() { f.plained = true; }};
    desk.wireAdding(f);
    return f;
  };
  const type = (f, line, note = f.note.value) => { f.line.value = line; f.note.value = note; f.line.heard.input.forEach((on) => on()); };
  const holds = (f, line, note, why) => assert.deepEqual([f.line.value, f.note.value], [line, note], why);
  let f = open();
  type(f, "Call the lawyer", "About the will");
  f = open();
  holds(f, "Call the lawyer", "About the will", "kept while another page was looked at");
  // a suggestion takes the form whole, and what was being written comes back after it
  desk.suggestDraft("Buy lamp oil");
  holds(f, "Buy lamp oil", "");
  assert.match(f.hint.textContent, /comes back once this is added/);
  desk.suggestDraft("Buy wicks", "Ten of them");
  holds(f, "Buy wicks", "Ten of them", "the one nobody changed makes room");
  let sent = desk.keepDraft();
  f = open(); // the answer finds another page open
  holds(f, "Buy wicks", "Ten of them");
  desk.draftAdded(sent);
  holds(f, "Call the lawyer", "About the will");
  assert.deepEqual([f.plained, f.hint.textContent], [true, ""]);
  // more was typed while it was sent: that stays
  sent = desk.keepDraft();
  type(f, "Call the lawyer at nine");
  desk.draftAdded(sent);
  holds(f, "Call the lawyer at nine", "About the will");
  // a suggestion that was changed and then cleared away gives the form back
  desk.suggestDraft("Buy lamp oil");
  type(f, "Buy lamp oil today");
  type(f, "", "");
  f.line.heard.change.forEach((on) => on());
  holds(f, "Call the lawyer at nine", "About the will");
  // none of it shows while the vault is locked, and one added meanwhile doesn't come back
  sent = desk.keepDraft();
  vault.turn(true);
  holds(f, "", "");
  f = open();
  holds(f, "", "");
  type(f, "Water the ferns");
  vault.turn(false);
  holds(f, "Water the ferns", "", "what was typed meanwhile stays in front");
  assert.match(f.hint.textContent, /comes back/);
  vault.turn(true);
  desk.draftAdded(sent);
  vault.turn(false);
  holds(f, "Water the ferns", "");
  desk.draftAdded(desk.keepDraft());
  holds(f, "", "", "all of it was added");
  f = open();
  holds(f, "", "");
}
// What is written in a task's note is never lost: not by a failure, not by somebody else's change
{
  let held = {state: "here", id: "n", text: "Old", version: 3, writer: "owner"};
  const says = [], works = async (body) => {
    if (!body) return [200, {note: held}];
    if (["version", "id"].some((k) => (body.note[k] ?? null) !== (held?.[k] ?? null))) return [409, {error: "changed"}];
    held = body.note.text === null ? null : {...held, text: body.note.text, version: (held?.version ?? 0) + 1};
    return [200, {note: held}];
  };
  server.answer = works;
  const d = notes.taskDraft("t");
  d.say = (text) => says.push(text);
  await d.look();
  d.type("Old and new");
  assert.equal(server.asked.length, 1, "nothing is sent while the typing goes on");
  await tick();
  assert.deepEqual([held.text, held.version, d.state, d.typed], ["Old and new", 4, "saved", null]);

  server.answer = async () => [500, {error: "busy"}];
  d.type("Kept");
  await tick();
  assert.deepEqual([d.state, d.typed, held.text], ["failed", "Kept", "Old and new"]);
  assert.match(says.pop(), /kept on this page/, "said, when its box isn't there to say it");
  server.answer = works;
  await tick();
  assert.deepEqual([d.state, held.text], ["saved", "Kept"], "it tries again by itself");
  assert.match(says.pop(), /is saved/);

  // the answer was lost, not the words
  server.answer = async (body) => { if (body) await works(body); server.answer = works; return [503, {error: "gone"}]; };
  d.type("Arrived");
  await tick();
  assert.equal(d.state, "failed");
  await tick();
  assert.deepEqual([d.state, d.typed, held.text], ["saved", null, "Arrived"]);

  // only its number moved: sent once more
  held = {...held, version: 20};
  d.type("After a new name");
  await tick();
  assert.deepEqual([d.state, held.text, held.version], ["saved", "After a new name", 21]);

  // somebody else wrote
  held = {...held, text: "Theirs", version: 30};
  d.type("Mine");
  await tick();
  assert.deepEqual([d.state, d.typed, d.other.text, held.text], ["changed", "Mine", "Theirs", "Theirs"]);
  d.type("Mine, more");
  await tick();
  pageEvents.hashchange();
  await tick();
  assert.equal(held.text, "Theirs", "never written over without being told to");
  await d.keepMine();
  assert.deepEqual([d.state, held.text], ["saved", "Mine, more"]);
  held = {...held, text: "Theirs again", version: 40};
  d.type("Mine again");
  await tick();
  d.takeTheirs();
  assert.deepEqual([d.typed, d.note.text, held.text], [null, "Theirs again", "Theirs again"]);

  // an empty box may be on its way to another text; left empty, the note goes
  d.type("");
  await tick();
  assert.ok(held);
  await d.save(true);
  assert.equal(held, null);
  d.type("Back");
  pageEvents.hashchange();
  await tick();
  assert.equal(held.text, "Back", "leaving the page saves without the pause");

  // the vault: what was typed is kept, out of sight, and saved when it opens
  let locked = true;
  server.answer = async (body) => !locked ? works(body) : body ? [409, {error: "locked"}] : [200, {note: {state: "vault"}}];
  d.type("Private");
  vault.turn(true);
  await tick();
  assert.deepEqual([d.state, d.typed, d.shut, held.text], ["vault", "Private", true, "Back"]);
  let asks = 0;
  pageEvents.beforeunload({preventDefault: () => asks++});
  assert.equal(asks, 0, "on its way out");
  await tick();
  locked = false;
  vault.turn(false);
  await tick();
  assert.deepEqual([d.state, d.typed, held.text], ["saved", null, "Private"]);
  vault.turn(true);
  assert.notEqual(notes.taskDraft("t"), d, "a text of the vault isn't kept once it locks");
}
console.log("A task's line and note: escaping, saving, failures, changes elsewhere and the vault passed.");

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
  const longRow = told.logRow({...line, text: "word ".repeat(200), report: "ep_1", task: "at_1"});
  assert.match(longRow, /Show all/);
  assert.match(longRow, /href="#\/agents\/ag_0\/tasks\/at_1">Whole report</);
  assert.match(told.logRow({...line, about: "read example.com/a", text: "**Yes**", task: "at_1"}), /href="https:\/\/example\.com\/a"[^]*<strong>Yes<\/strong>[^]*>Open the task</);
  assert.doesNotMatch(longRow, /Whole message/);
  assert.match(told.logRow({...line, only_open: "Not <here>"}), /class="meta">Not &lt;here&gt;</);
  assert.match(told.logRow({...line, moment: "note", message: "am_1"}), /data-message="am_1">Whole message/);
  const asks = {...line, moment: "needs_you", label: "Needs you", waiting: true};
  assert.match(told.logRow(asks), /href="#\/agents\/decisions">Decide/);
  assert.doesNotMatch(told.logRow({...asks, waiting: false}), /decisions|tag-now/);
  assert.doesNotMatch(told.logRow({...asks, text: "curl https://example.com/x"}), /href="https/, "what it wants to do is no link");
  const comms = {detail: "normal", moments: ["finished", "didnt_finish", "needs_you"], note: "", choices: {detail: ["short", "normal", "full"],
    moments: [["started", "Started"], ["finished", "Finished"], ["didnt_finish", "Didn't finish"], ["needs_you", "Needs you"]].map(([id, label]) => ({id, label})), note_chars: 600}};
  const settings = told.commsSection(comms, "ag_0");
  assert.equal((settings.match(/checked/g) || []).length, 3);
  assert.match(settings, /value="started" >/);
  assert.match(settings, /never what the agent may do/);
  assert.match(settings, /ag_0\/memory/);
  assert.doesNotMatch(told.commsSection(comms, "ag_0", true), /memory|textarea/, "a connected app has no Memory to tell");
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
  assert.match(three, /Give an agent its own channel[^]*Scout &amp; co/);
  assert.match(three, /Nothing from your vault is ever sent/);
  const going = card({ ...paired, last_sent: "2026-05-01T08:12:00Z" });
  assert.doesNotMatch(going, /3\. /);
  assert.match(going, /<summary>What it shows, where and when [^]*Give an agent its own channel/, "behind a heading that says where");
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
  assert.match(off, /an agent's own channel, that agent answers and keeps what you tell it\. Ask it for work, and that waits for your OK in Hearthloom\./);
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

  // an agent's own channel, on its Messages tab: what is so in one line, with the server's reason when it
  // isn't the one who answers there, and how to change it
  const tell = (channel, v = view) => told.placeRows({ ...v, channels: [entry(channel)] }, "ag_1");
  const plain = (html) => html.split(/<[^>]*>/).join("").replace(/\s+/g, " ").trim();
  const on = { ...paired, answers };
  const hearth = { id: "C2", name: "#hearth", dm: false };
  const its = (more = {}, why = null) => ({ ...on, places: { ag_1: { id: "C1", name: "#scout <i>", dm: false, why } }, ...more });
  const own = "Its Chat channel: #scout &lt;i&gt;.";
  const none = "No Chat channel of its own";
  for (const [channel, says] of [
    [its(), `${own} Write there and it answers you. Change`],
    [its({}, "Pilot <b> writes there too, so Ask answers there."), `${own} Pilot &lt;b&gt; writes there too, so Ask answers there. Change`],
    [its({ answers: paired.answers }, "Pilot writes there too."), `${own} It doesn't answer there until you turn answers on. Change`],
    [its({ answers: { ...answers, cant: "No <provider> here." } }), `${own} No &lt;provider&gt; here. Change`],
    [its({ status: "paused" }), `${own} Chat is paused, so nothing is sent or answered there. Change`],
    [its({ status: "no_tokens" }), `${own} Chat needs its tokens again, so nothing is sent or answered there. Change`],
    [its({ senders: { only: ["ag_2"] } }), `${own} Write there and it answers you. Its own messages stay in Hearthloom: you left it out. Change`],
    [its({ mine: false }), `${own} Write there and it answers you. Change it on Den.`],
    [on, `${none}: its messages go to your direct messages. Choose one`],
    [{ ...on, place: hearth }, `${none}: its messages go to #hearth. Choose one`],
    [{ ...on, place: hearth, places: { ag_1: paired.place } }, `${none}: its messages go to your direct messages. Choose one`],
    [{ ...on, senders: { only: [] } }, `${none}: its messages stay in Hearthloom. Choose one`],
    [{ ...on, status: "paused" }, `${none}. Chat is paused, so nothing is sent. Choose one`],
  ]) assert.equal(plain(tell(channel)), says);
  assert.equal(plain(tell(its(), shut)), `${own} Write there and it answers you. Unlock your vault to change it.`);
  assert.doesNotMatch(tell(its(), shut) + tell(its({ mine: false })), /data-do=/);
  for (const channel of [null, { ...paired, status: "connected", place: { id: "", name: "", dm: false } }]) assert.equal(tell(channel), "");
  for (const [state, shown] of [[{}, true], [{ locked: true }, true], [{ roster: { agents: [{ ...roster[0], connected_app: true }] } }, false]]) {
    render.state({ ...data, ...state }, "ag_0/messages");
    render.paint();
    assert.equal(/data-places-of="ag_0"/.test(body.innerHTML), shown, "never for an app Hearthloom doesn't run");
  }

  // the form sends this agent's place and nothing else, and keeps what was chosen when that fails
  const marks = { ".place-said": "place-said", select: "<select", "form .btn": "<form", ".load-retry": "load-retry",
    '[data-do="look"]': 'data-do="look"', '[data-do="change"]': 'data-do="change"' };
  let parts = {};
  const el = { dataset: { placesOf: "ag_1" }, isConnected: true, html: "",
    get innerHTML() { return this.html; },
    set innerHTML(html) { Object.values(parts).forEach((p) => { p.isConnected = false; }); parts = {}; this.html = html; },
    replaceChildren() { this.innerHTML = ""; },
    querySelector(q) {
      if (!this.html.includes(marks[q])) return null;
      return parts[q] ||= { value: this.html.match(/value="([^"]*)" selected/)?.[1] || "", textContent: "", innerHTML: "", isConnected: true, focus() {} };
    } };
  const click = (what) => el.onclick({ target: { closest: () => ({ dataset: { do: what, channel: "chat" } }) } });
  const save = (place) => { parts.select.value = place; return el.onsubmit({ preventDefault() {} }); };
  const said = () => parts[".place-said"]?.textContent;
  let held = on;
  let open = true;
  let fail = "";
  const asked = [];
  const posts = [];
  const now = () => ({ ...view, vault_open: open, channels: [entry(held)] });
  const api = async (url) => {
    asked.push(url);
    if (fail) throw new Error(fail);
    return url.endsWith("/places") ? { places: [{ id: "C1", name: "#scout" }, { id: "C2", name: "#hearth" }] } : now();
  };
  const apiPost = async (url, b) => {
    posts.push([url, b]);
    if (fail) throw new Error(fail);
    held = { ...held, places: b.places.ag_1 ? { ag_1: { id: b.places.ag_1, name: "#scout", dm: false, why: null } } : {} };
    return now();
  };
  held = { ...on, place: hearth };
  await Promise.all([told.wirePlaces({ querySelectorAll: () => [el] }, { api, apiPost }), new Promise((r) => setTimeout(r))]);
  assert.equal(plain(el.innerHTML), `${none}: its messages go to #hearth. Choose one`);
  await click("change");
  assert.deepEqual(asked, ["/v1/channels", "/v1/channels/chat/places"], "looked for as it opens");
  assert.match(el.innerHTML, /Chat channel <select><option value="">None of its own<\/option><\/select>[^]*Make one\.[^]*Look again[^]*Save[^]*Cancel/);
  assert.match(parts.select.innerHTML, /value="C1" >#scout<[^]*value="C2" >#hearth \(others write there too\)</);
  assert.equal(said(), "");
  fail = "1 other person is in #scout";
  await save("C1");
  assert.deepEqual([said(), parts.select.value, parts["form .btn"].disabled], [fail, "C1", false]);
  fail = "";
  await save("C1");
  assert.deepEqual(posts.at(-1), ["/v1/channels/chat/settings", { places: { ag_1: "C1" } }]);
  assert.equal(plain(el.innerHTML), "Its Chat channel: #scout. Write there and it answers you. Change");
  assert.equal(said(), "Saved.");
  const before = posts.length;
  await click("change");
  await save("C1");
  assert.equal(posts.length, before, "nothing changed, nothing sent");
  assert.doesNotMatch(el.innerHTML, /<form/);
  await click("change");
  await save("");
  assert.deepEqual(posts.at(-1)[1], { places: { ag_1: null } });
  await click("change");
  await click("cancel");
  assert.equal(plain(el.innerHTML), `${none}: its messages go to #hearth. Choose one`);
  // a lock closes the form, and what was on its way isn't painted over what shows then
  await click("change");
  const late = save("C1");
  open = false;
  vault.turn(true);
  await late;
  await new Promise((r) => setTimeout(r));
  assert.match(plain(el.innerHTML), /Unlock your vault to change it\.$/);
  assert.doesNotMatch(el.innerHTML, /<form|data-do=/);
  fail = "no";
  vault.turn(false);
  await new Promise((r) => setTimeout(r));
  assert.match(el.innerHTML, /Couldn't load its channel[^]*Retry/);
  vault.watchers.length = 0;
}
console.log("Connection cards passed.");
// Every polling result goes through the shared lock-change handler.
{
  const look = source("app.js").match(/async function refreshVault\(\) \{[\s\S]*?\n\}/)[0];
  let status;
  const refresh = new Function("api", "paintVault", `${look}\nreturn refreshVault;`)(
    async () => ({ locked: true }), (value) => { status = value; });
  await refresh();
  assert.deepEqual(status, { locked: true });
}
// Memory: what the owner told an agent. Words are escaped and what can't be seen in them is marked; nothing
// of it with the vault locked; nothing typed is lost to a failed save, a repaint or another row's Edit.
{
  const at = "2026-05-01T12:00:00Z";
  const thing = (id, words, via = "") => ({ id, words, via, at, live: true });
  const rows = memory.memoryRows([thing("gd_2", "Use <b>metres</b>\nAlways\u{200B}", "slack"), thing("gd_1", "Be brief.", "<fax>")]);
  assert.ok(rows.includes('Use &lt;b&gt;metres&lt;/b&gt;\nAlways<mark class="unseen">⟦U+200B⟧</mark>'), rows);
  assert.match(rows, /1 May 2026<\/time> · said in Slack/);
  assert.match(rows, /said in &lt;fax&gt;/);
  assert.doesNotMatch(memory.memoryRows([thing("gd_1", "a\tb\r\nc")]), /unseen|said in/);
  assert.match(memory.memoryRows([]), /Nothing yet\./);
  assert.equal(memory.leftOf("x".repeat(400), 600), "");
  assert.equal(memory.leftOf("x".repeat(599), 600), "1 character left");
  assert.equal(memory.leftOf("😀".repeat(602), 600), "2 characters too many");

  assert.equal(memory.toldLine(null), "");
  assert.match(memory.toldLine({ n: 5, newest: at }), /Had what you told it: 5 things, the newest from 1 May 2026\./);
  assert.match(memory.toldLine({ n: 1, newest: at }), /: 1 thing, from 1 May 2026\./);
  const thisYear = `${new Date().getFullYear()}-01-01T12:00:00Z`;
  assert.match(memory.toldLine({ n: 1, newest: thisYear }), /from 1 January\./);
  const job = (told) => ({ task: { id: "at_1", request: "Count", brief: "Count", status: "done", result: "Twelve", told }, line: "Count", state: "finished", times: { finished: at } });
  for (const [told, said] of [[{ n: 2, newest: at }, true], [null, false]]) {
    assert.equal(/Had what you told it: 2 things/.test(Object.fromEntries(work.taskParts(job(told))).told), said);
  }

  // the tab: where it stands, locked, and for an app Hearthloom never runs
  render.state(data, "ag_0/memory");
  render.paint();
  assert.match(body.innerHTML, /data-memory-of="ag_0"/);
  assert.match(body.innerHTML, />Messages<\/a><a [^>]*aria-current="page">Memory<\/a><a [^>]*>Access/);
  render.state({ ...data, locked: true }, "ag_0/memory");
  render.paint();
  assert.doesNotMatch(body.innerHTML, /data-memory-of/);
  assert.match(body.innerHTML, /Unlock the vault/);
  render.state({ ...data, roster: { agents: [{ ...roster[0], connected_app: true }] } }, "ag_0/memory");
  render.paint();
  assert.doesNotMatch(body.innerHTML, /data-memory-of|>Memory</);
  assert.match(body.innerHTML, /Open Connected apps/);

  // the earlier note: shown while it has words, one line to Memory without, gone once saved empty
  const comms = { detail: "normal", moments: [], note: "", choices: { detail: ["normal"], moments: [], note_chars: 600 } };
  const none = told.commsSection(comms, "ag_0");
  assert.doesNotMatch(none, /<textarea/);
  assert.match(none, /How should it write\? Tell it in <a href="#\/agents\/ag_0\/memory">Memory<\/a>/);
  const note = told.commsSection({ ...comms, note: "Say <what> it cost." }, "ag_0");
  assert.match(note, /An earlier note[^]*Say &lt;what&gt; it cost\.[^]*To tell it more, use <a href="#\/agents\/ag_0\/memory">/);
  const bits = { ".comms-save": {}, ".comms-said": {}, ".comms-sum": {}, ".comms-detail": { value: "normal" }, ".comms-text": { value: "" }, ".comms-note": {} };
  const sent = [];
  const settings = { dataset: { commsOf: "ag_0" }, querySelector: (q) => bits[q], querySelectorAll: () => [] };
  told.wireComms({ querySelectorAll: () => [settings] }, { apiPost: async (_, b) => { sent.push(b.comms); return { comms }; } });
  await bits[".comms-save"].onclick();
  assert.equal(sent[0].note, "");
  assert.match(bits[".comms-note"].outerHTML, /How should it write/);
  bits[".comms-text"] = null;
  await bits[".comms-save"].onclick();
  assert.ok(!("note" in sent[1]), "a note not shown is left as it is");

  // the box and the rows, against a server that keeps what it is told
  const part = () => ({ value: "", textContent: "", innerHTML: "", hidden: false, readOnly: false, focus() {}, scrollIntoView() {}, classList: { toggle() {} } });
  const page = () => {
    const parts = {};
    const el = { dataset: { memoryOf: "ag_0" }, isConnected: true, innerHTML: "", replaceChildren() { this.innerHTML = ""; },
      querySelector: (q) => q === '[data-do="undo"]' ? null : parts[q] ||= part() };
    const row = { dataset: {}, hidden: false };
    const click = async (what, id = "") => {
      row.dataset.told = id;
      await el.onclick({ target: { closest: () => ({ dataset: { do: what, id }, closest: () => row }) } });
    };
    const type = (value) => { parts[".memory-box"].value = value; el.oninput({ target: { matches: () => true, value } }); };
    return { el, click, type, box: () => parts[".memory-box"].value, save: () => parts['[data-do="save"]'].textContent,
      said: () => parts[".memory-said"].innerHTML, list: () => parts[".memory-list"].innerHTML };
  };
  let kept = [thing("gd_2", "Use metres."), thing("gd_1", "Be brief.")];
  let fail = "";
  let slow = null;
  const posts = [];
  const answer = (more = {}) => ({ agent: { id: "ag_0", name: "Scout <1>" }, most: { chars: 600 }, host_keeps_it: false, told: [...kept], removed: [], ...more });
  const apiPost = async (url, b) => {
    posts.push([url, b]);
    await slow;
    if (fail) throw new Error(fail);
    if (url.endsWith("/remove")) kept = kept.filter((t) => t.id !== b.id);
    else if (url.endsWith("/restore")) kept = [...kept, thing(b.id, "Be brief.")];
    else kept = [thing("gd_3", b.words), ...kept.filter((t) => t.id !== b.replaces)];
    return answer({ known: false });
  };
  const asked = [];
  const open = async () => {
    const p = page();
    memory.wireMemory({ querySelectorAll: () => [p.el] }, { api: async (url) => { asked.push(url); return answer(); }, apiPost });
    await new Promise((r) => setTimeout(r));
    return p;
  };
  let p = await open();
  assert.deepEqual(asked, ["/v1/agents/guidance?id=ag_0"]);
  assert.match(p.el.innerHTML, /Tell Scout &lt;1&gt; something to remember/);
  assert.match(p.el.innerHTML, /Scout &lt;1&gt;'s computer runs an older Hearthloom/);
  p.type("Sign off as Kestrel <b>");
  fail = "no <room>";
  await p.click("save");
  assert.equal(p.box(), "Sign off as Kestrel <b>", "a failed save keeps what was typed");
  assert.match(p.said(), /No &lt;room&gt;/);
  fail = "";
  p = await open();
  assert.equal(p.box(), "Sign off as Kestrel <b>", "so does a repaint");
  await p.click("edit", "gd_2");
  assert.equal(p.box(), "Use metres.");
  assert.equal(p.save(), "Save change");
  p.type("Use feet.");
  await p.click("edit", "gd_1");
  await p.click("edit", "gd_2");
  assert.equal(p.box(), "Use feet.", "a change begun waits while another is looked at");
  await p.click("save");
  assert.deepEqual(posts.at(-1), ["/v1/agents/guidance", { id: "ag_0", words: "Use feet.", replaces: "gd_2" }]);
  assert.equal(p.box(), "Sign off as Kestrel <b>", "and the new thing is back in the box");
  assert.equal(p.save(), "Remember this");
  await p.click("remove", "gd_1");
  assert.doesNotMatch(p.list(), /Be brief/);
  assert.match(p.said(), /Removed\. <button[^>]*data-do="undo" data-id="gd_1">Undo/);
  await p.click("undo", "gd_1");
  assert.deepEqual(posts.at(-1), ["/v1/agents/guidance/restore", { id: "gd_1" }]);
  assert.match(p.list(), /Be brief/);
  const before = posts.length;
  await p.click("edit", "gd_1");
  await p.click("save");
  assert.equal(posts.length, before, "the same words aren't said again");

  // left while a save is on its way: what is typed in the tab opened again outlives its answer
  const late = async (act) => {
    let go;
    slow = new Promise((r) => { go = r; });
    const saving = p.click("save");
    p.el.isConnected = false;
    p = await open();
    await act?.();
    go();
    await saving;
    slow = null;
    p = await open();
    return p.box();
  };
  p.type("Write in the morning.");
  assert.equal(await late(), "", "what was sent is gone");
  p.type("Write at noon.");
  const more = "Write at noon. Never on Sundays.";
  assert.equal(await late(() => p.type(more)), more, "what was typed since isn't");
  p.type("");
  await p.click("edit", "gd_1");
  p.type("Be short.");
  assert.equal(await late(() => p.type("Be kind.")), "Be kind.", "nor in a change begun");
  assert.equal(p.save(), "Remember this", "a new thing now: what it changed is gone");
  p.type("");

  vault.turn(true);
  assert.equal(p.el.innerHTML, "", "a lock takes the words away");
  vault.turn(false);
  p = await open();
  assert.equal(p.box(), "", "and what was typed");
  console.log("Memory: words, edit, undo, drafts and the lock passed.");
}

// An agent's tasks: rows, and one whole. What they say is anyone's words, so each screen is looked over for
// a link that leads nowhere, a table come back, an id or a Markdown mark in sight.
{
  const ROUTES = new RegExp(`^(?:https?://[^ "]+|#/(?:tend|desk(?:/tasks(?:/tk_\\w+)?)?|notes/nt_\\w+|episode/ep_\\w+|ask/ask_\\w+`
    + `|agents(?:/(?:decisions|runs(?:/at_\\w+)?|schedules|ag_\\w+(?:/(?:messages|tasks(?:/at_\\w+)?))?))?))$`);
  const seen = (html) => html.replace(/<(code|pre)\b[^]*?<\/\1>/g, " ").split(/<[^>]*>/).join(" ").replace(/&[a-z#0-9]+;/g, "'").replace(/\s+/g, " ").trim();
  const clean = (html, what, tables = 0) => {
    for (const [, href] of html.matchAll(/\shref="([^"]*)"/g)) assert.match(href, ROUTES, `${what}: a link that leads nowhere`);
    assert.equal((html.match(/<table/g) || []).length, tables, `${what}: a table`);
    assert.doesNotMatch(seen(html), /\b(?:at|ag|ao|ap|ep|nt|tk|qr|or|ask)_[0-9a-z]{2,}/, `${what}: an id in sight`);
    assert.doesNotMatch(seen(html), /\*\*|\]\(|`|(?:^| )#{1,6} |\|[ -]*-{3}|\bundefined\b|\bnull\b|\bNaN\b/, `${what}: a mark in sight`);
    assert.ok(!/<script|\son\w+=/i.test(html.split("&lt;").join("")), `${what}: their words as code`);
    return seen(html);
  };
  const now = new Date(2027, 0, 1, 15, 0);
  const at = (day, hour = 9) => new Date(2026, 11, day, hour, 12).toISOString();
  const row = (more) => ({ id: "at_a1", agent: { id: "ag_0", name: "Marketing lead" }, line: "Count the boats", from: { kind: "you" }, state: "finished",
    says: "Finished.", excerpt: null, report_closed: false, has_report: true, started: at(31), finished: at(31), seconds: 1080, waiting_ok: false, checks: null, ...more });
  const one = (more, ...rest) => clean(work.taskRow(row(more), "#/agents/ag_0/tasks", ...rest), JSON.stringify(more));

  // one row: what it was, how it went, when; its own link, and an address's beside it
  const plainRow = work.taskRow(row({ line: "Read example.com/boats and count", excerpt: "**Twelve** boats:\n- [red](https://example.com/r) ones\n\n| a | b |\n|---|---|\n| 1 | 2 |" }), "#/agents/ag_0/tasks");
  assert.match(clean(plainRow, "a row"), /^Read example\.com\/boats and count Finished · \d+:12 \S+ · took 18 min Twelve boats: red ones$/);
  assert.match(plainRow, /class="run-open" href="#\/agents\/ag_0\/tasks\/at_a1"/);
  assert.match(plainRow, /href="https:\/\/example\.com\/boats"/);
  assert.doesNotMatch(plainRow, /<a [^>]*>(?:(?!<\/a>)[^])*<a /, "no link within a link");
  assert.match(one({ state: "waiting", waiting_ok: true, says: "Waiting for your OK before it starts.", finished: null, seconds: null }), /^Count the boats Needs your OK$/);
  assert.match(one({ state: "working", says: "Running.", finished: null, seconds: 65 }), /Working · 1 min so far$/);
  assert.match(one({ state: "unfinished", says: "Failed. Probably it ran out of time.", excerpt: "it ran past its limit" }), /Didn't finish · .* Failed\. Probably it ran out of time\. It ran past its limit$/);
  assert.match(one({ state: "declined", says: 'It never ran: your agent settings don\'t allow "spend" actions.' }), /Not started · .* It never ran/);
  assert.match(one({ report_closed: true, excerpt: null }), /Unlock the vault to read its report\.$/);
  assert.match(one({ from: { kind: "schedule", name: "Weekly <plan>" }, checks: { passed: 1, of: 2 } }), /1 of 2 checks passed · on the schedule Weekly 'plan'/);
  assert.match(one({}, true), /^Marketing lead Count the boats/);
  assert.equal(work.taskRow(row({ line: "<script>x</script> &" }), "#/agents/runs").includes("<script"), false);

  // the days, those under way first
  const list = clean(work.taskRows([row({ state: "working", finished: null })], [row({ finished: new Date(2027, 0, 1, 8).toISOString() }),
    row({ finished: at(31) }), row({ finished: at(31, 7) }), row({ finished: at(30) }), row({ finished: new Date(2025, 11, 30).toISOString() })], "#/agents/ag_0/tasks", false, now), "the list");
  assert.deepEqual(list.match(/Now|Today|Yesterday|\w{3}, Dec 30(?:, 2025)?/g), ["Now", "Today", "Yesterday", "Wed, Dec 30", "Tue, Dec 30, 2025"]);
  for (const [seconds, says] of [[0.4, "1 sec"], [40, "40 sec"], [1080, "18 min"], [3599, "1 h"], [3900, "1 h 5 min"], [86400, "1 day"], [190800, "2 days 5 h"]]) {
    assert.equal(work.lasted(seconds), says);
  }

  // the report says DONE or NOT DONE first, and the page says it in its own words
  for (const [text, body] of [["DONE. Twelve.", "Twelve."], ["**NOT DONE**: no oars", "no oars"], ["Done", ""], ["# DONE\n\nTwelve", "Twelve"], ["DONE:twelve", "twelve"],
    ["DONE - twelve", "twelve"], ["DONE\n- red", "- red"], ["DONE.txt is there", "DONE.txt is there"], ["Done-ish", "Done-ish"], ["Donetsk is far", "Donetsk is far"]]) {
    assert.equal(work.reportBody(text), body, text);
  }

  // what it read, in words; a cut address is no link
  assert.match(work.readFrom("a web page (https://example.com/a?b=\"c d\")"), /href="https:\/\/example\.com\/a\?b=%22c%20d%22"/);
  assert.doesNotMatch(work.readFrom(`a web page (https://example.com/${"a".repeat(150)})`), /href/);
  assert.match(work.readFrom("what the fetch task at_0123456789 brought back"), /href="#\/agents\/runs\/at_0123456789">What another task brought back/);
  assert.equal(work.readFrom("results from another tool (mcp__mail__find)"), "Results from another tool");

  // one task, whole
  const whole = { task: { id: "at_a1", request: "Count the boats.\n\nThey are at example.com/boats", brief: "Count the boats. Say DONE.", status: "done",
    result: "DONE. Twelve.\n\n## Where\n\n| where | boats |\n|---|---|\n| shed | 12 |", told: { n: 2, newest: at(20) }, ask_id: "ask_1",
    inputs: [{ what: "a web page (https://example.com/boats)" }, { what: "a web page (https://example.com/boats)" }, { what: "what the fetch task at_0123456789 brought back" }],
    outputs: [{ kind: "note", id: "nt_1" }, { kind: "note", id: "nt_2" }, { kind: "proposal", id: "qr_1" }, { kind: "fact", id: "ep_2" }, { kind: "task", id: "tk_2" }] },
    agent: { id: "ag_0", name: "Marketing lead" }, line: "Count the boats", from: { kind: "ask" }, state: "finished", says: "Finished.", report_closed: false,
    approvals: [{ id: "ap_1", kind: "dispatch", status: "approved", decided_by: "human:owner", decided_at: at(30) }, { id: "ap_2", kind: "tool", status: "auto", decided_by: "system:governance", summary: "ls -l" },
      { id: "ap_3", kind: "tool", status: "denied", decided_by: "human:owner", summary: "curl example.com/x" }],
    checks: { recipe: null, checks: [{ index: 0, check: { kind: "owner", question: "Is it twelve?" }, answered: false }, { index: 1, check: { kind: "file", path: "boats.md" }, passed: true, answered: true, note: "boats.md is there" }] },
    times: { created: at(30), started: at(30), finished: at(30, 10), seconds: 3600 }, report: { episode: "ep_1" }, cost: { usd: 0.123, estimated: true, models: ["big-model-1"] },
    todo: { id: "tk_1", line: "Boats" }, next: [row({ id: "at_b2", agent: { id: "ag_1", name: "Research assistant" }, finished: null, seconds: null })] };
  const log = { keep_days: 30, messages: [{ id: "al_2", at: at(30), moment: "finished", label: "Finished", text: "Twelve.", about: whole.task.request, task: "at_a1", report: "ep_1", agent: whole.agent,
    delivery: [{ channel: "chat", state: "sent", label: "Sent to Chat" }] }, { id: "al_1", at: at(30), moment: "needs_you", waiting: true, label: "Needs you", text: "It needs your OK", about: "A message to Priya", task: "at_a1", agent: whole.agent }] };
  const shown = (card, more = {}) => { const parts = work.taskParts(card, { log, names: { nt_1: "Boats & oars", ep_2: "", tk_2: "Ask Priya" }, approvalRows: render.approvalRows, base: "#/agents/runs", ...more });
    return [parts.map(([, html]) => html).join("\n"), Object.fromEntries(parts)]; };
  const [page, parts] = shown(whole);
  const text = clean(page, "one task", 1);
  for (const says of ["You asked for it in Ask , on your task list", "took 1 h · $0.12, estimated from a subscription", "What was asked Count the boats. They are at example.com/boats", "Its report Twelve.",
    "Is it twelve? Yes No", "boats.md is there passed", "Sent to Chat", "https://example.com/boats (2 times)", "What another task brought back", "A note: Boats ' oars", "A note you can't open now",
    "A suggestion for your memories", "A memory: Open it", "A task on your list: Ask Priya", "You let it start", "You didn't allow curl example.com/x", "1 action your rules allowed", "What came next Research assistant Count the boats",
    "Had what you told it: 2 things"]) assert.ok(text.includes(says), `one task says: ${says}\n${text}`);
  assert.doesNotMatch(text, /DONE\. Twelve|big-model/);
  assert.match(parts.messages, /A message to Priya[^]*Decide/, "what waits elsewhere says where");
  assert.doesNotMatch(parts.messages, /Whole report|Open the task/, "it is this task");
  assert.match(parts.told, /<details data-fold="told">/);
  assert.doesNotMatch(parts.answers, /href/, "nor is what it was told no to");

  // a task an agent made is on no list of the owner's
  assert.doesNotMatch(shown({ ...whole, from: { kind: "agent", name: "Scout" }, todo: { id: "ao_1", line: "Boats" } })[0], /desk\/tasks\/ao_|your task list/);

  // nothing of a part that is empty
  const bare = { task: { request: "Count", brief: "Count", status: "done" }, line: "Count", state: "finished", says: "Finished.", times: { finished: at(30) } };
  assert.match(clean(shown(bare, { log: { keep_days: 30, messages: [] } })[0], "a bare task"), /^Count Finished · \S+ You asked for it$/);
  // the vault shut: that there is a report, and nothing that could repeat it
  const [closed] = shown({ ...whole, report_closed: true, report: null, task: { ...whole.task, result: null } });
  assert.match(clean(closed, "the vault shut"), /Unlock the vault to read its report\./);
  assert.doesNotMatch(closed, /What it was told|What it read|What it wrote|actions? your rules|curl/);
  const [away] = shown({ ...bare, brief_closed: true, task: { ...bare.task, brief: null } }, { log: { keep_days: 30, messages: [] } });
  assert.match(clean(away, "its note in the vault"), /What it was told Unlock the vault to read it\./);
  // waiting for the OK: what is decided on shows the request, once
  const [waits] = shown({ ...bare, agent: whole.agent, state: "waiting", says: "Waiting for your OK before it starts.", times: { created: at(30) },
    task: { ...bare.task, status: "proposed", request: "Count\nall of them", brief: "Count\nall of them. Say DONE." },
    approvals: [{ id: "ap_9", kind: "dispatch", status: "pending", summary: "Marketing lead", request: "Count\nall of them", brief: "Count\nall of them. Say DONE." }] }, { log: { keep_days: 30, messages: [] } });
  assert.match(waits, /Needs your OK[^]*data-yes="1"/);
  assert.doesNotMatch(waits, /What was asked|What it was told|data-act="stop"/);
  // couldn't be read, and never kept
  assert.match(shown(bare, { log: null })[0], /Couldn't load its messages/);
  assert.match(shown({ ...bare, times: { started: at(1), finished: new Date(Date.now() - 40 * 864e5).toISOString() } }, { log: { keep_days: 30, messages: [] } })[0], /kept for 30 days/);
  for (const [cost, says] of [[{ usd: null }, "cost not known"], [{ usd: 0.001 }, "less than $0.01"], [{ usd: 2, unknown: 1 }, "at least $2.00"]]) {
    assert.ok(seen(shown({ ...bare, cost })[0]).includes(says), says);
  }

  // where they stand: a tab of the agent's page under both its names, and History, open without the vault
  for (const [route, of, task] of [["ag_0/tasks", "ag_0", ""], ["ag_0/results", "ag_0", ""], ["ag_0/tasks/at_a1", "ag_0", "at_a1"], ["runs", "", ""], ["runs/at_a1", "", "at_a1"]]) {
    for (const locked of [true, false]) {
      render.state({ ...data, locked }, route);
      render.paint();
      assert.match(body.innerHTML, new RegExp(`data-tasks-of="${of}"`), route);
      assert.equal(shownTasks.at(-1), task, route);
      assert.doesNotMatch(body.innerHTML, /<table|spend-scroll/, route);
      if (of) assert.match(body.innerHTML, /tasks" aria-current="page">Tasks</, route);
    }
  }
  const wanted = [];
  target.isConnected = true;
  context.location.hash = "#/agents/ag_0/tasks";
  await render.mount(target, { api: async (url) => { wanted.push(url); return { locked: false, agents: roster }; } });
  assert.deepEqual(wanted, ["/v1/agents/roster"], "the tasks wait for nothing else of the page");

  // the last report says what was asked and opens the task, and a to-do an agent closed opens its run
  const last = [{ ...roster[0], last_report: { line: "Count the boats", title: "Marketing lead: Count the boats at len", link: "#/agents/ag_0/tasks/at_a1", at: at(30) } }];
  for (const route of ["", "ag_0/work"]) {
    render.state({ ...data, roster: { agents: last } }, route);
    render.paint();
    assert.match(body.innerHTML, /<a href="#\/agents\/ag_0\/tasks\/at_a1">Count the boats<\/a>/, route);
  }
  assert.match(summaries.changed(digest, [{ id: "tk_1", agent: "Hand", agent_id: "ag_1", job: "at_9", how: "said", at: "2026-01-02" }]), /#\/agents\/ag_1\/tasks\/at_9/);
  assert.match(summaries.changed({ counts: { moved: 1 }, moved: [{ agent: "Hand", request: "x", link: "#/agents/ag_1/tasks/at_9" }] }), /#\/agents\/ag_1\/tasks\/at_9/);

  // a memory Ask cites opens as itself; what can't be named is no link and shows no id
  const cite = new Function("api", "esc", "CITE_ICONS", "openCitation", `${source("app.js").match(/^async function resolveCitations[\s\S]*?^}$/m)[0]}\nreturn resolveCitations;`)(
    async () => ({ refs: [{ id: "ep_1", kind: "episode", label: "agent/agent_task: Boats", route: "search" }] }), esc, { episode: "•" }, () => {});
  const host = { innerHTML: "", querySelectorAll: () => [] };
  await cite(["ep_1", "ep_2", "nt_3"], host);
  assert.match(host.innerHTML, /href="#\/episode\/ep_1"[^]*<span>Boats<[^]*href="#\/episode\/ep_2"[^]*A memory/);
  assert.equal(clean(host.innerHTML, "citations"), "• Boats • A memory Can't be shown now");

  // none of the pages about agents looks a thing up by its id, or goes to the tab's old name
  for (const name of ["agents.js", "agent-tasks.js", "messages.js", "supervision.js"]) assert.doesNotMatch(source(name), /#\/search\/|\/results[`"]/, name);
  // and the rows stay rows: whole width, no column, nothing to the right, every word able to wrap
  const css = fs.readFileSync(path.join(assets, "app.css"), "utf8");
  const block = css.slice(css.indexOf("/* an agent's tasks:"), css.indexOf("/* messaging channels (channels.js) */"));
  assert.match(block, /\.agent-runs \{[^}]*overflow-wrap: anywhere/);
  assert.doesNotMatch(block, /grid-template|display: table|float:|nowrap|text-align: right|flex-end|space-between/);
  assert.doesNotMatch(css, /agent-activity/);
  console.log("An agent's tasks: rows, days, one task whole, the vault shut, links, ids and marks passed.");
}
process.exit(0); // the Desk keeps looking while an agent has a task
