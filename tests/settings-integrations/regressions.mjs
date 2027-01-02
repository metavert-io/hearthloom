import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => fs.readFileSync(path.join(root, "crates/hearthloom-daemon/assets", file), "utf8");
const source = (file) => read(file).replace(/^import .*?;\n/gms, "").replace(/^export /gm, "");
const evaluate = (file, exports, deps = {}) => new Function(...Object.keys(deps), `${source(file)}\nreturn {${exports}};`)(...Object.values(deps));
const fn = (file, name) => source(file).match(new RegExp(`(?:async )?function ${name}\\([^]*?\\n\\}`))[0];
const tick = () => new Promise((resolve) => setImmediate(resolve));
const pending = () => { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; };
const errors = [];
const loadError = (host, name, retry) => { host.innerHTML = `Couldn't load ${name}. Retry`; host.retry = retry; errors.push(name); };
const config = evaluate("configuration.js", "escape,configurationRoute,heading,wireDirty,region,wireSearch,directoryRows,updateDirectoryState,watchVault,vaultEpoch,configurationVaultChanged,unsavedConfiguration,leaveConfiguration", { loadError, location:{hash:"#/settings"}, document:{createElement:()=>({})} });
const imports = evaluate("integration-imports.js", "IMPORTS,importId,importStatusKey,importStatusLine", { esc: config.escape });
const index = evaluate("integrations-index.js", "connectionCatalog,connectedRows,CONNECTION_PATHS", { ...config, ...imports });
const passes = evaluate("settings-background.js", "PASS_COPY,PASS_GROUPS,groupWait,passState,passRow", {...config,esc:config.escape});
const settings = evaluate("settings.js", "SETTINGS,loadDirectoryStates", { ...config, ...index, ...passes });
const noop = () => {};
const element = () => ({ isConnected: true, innerHTML: "", textContent: "", hidden: false, value: "", dataset: {},
  addEventListener(name, callback) { this[`on${name}`] = callback; }, replaceChildren() { this.innerHTML = ""; this.textContent = ""; },
  querySelectorAll: () => [], classList: { add: noop, contains: () => false } });

// B1: completion is synchronous to the link click; failures roll back for all callers.
{
  const post = pending(); let paints = 0;
  const subject = new Function("apiPost", "paintOnboardingHero", `let onboardingState="active";${fn("app.js", "setOnboarding")}\nreturn {setOnboarding,state:()=>onboardingState};`)(() => post.promise, () => paints++);
  const result = subject.setOnboarding("done");
  assert.equal(subject.state(), "done"); assert.equal(paints, 1);
  post.reject(Error("offline")); await assert.rejects(result, /offline/);
  assert.equal(subject.state(), "active"); assert.equal(paints, 2);
  for (const state of ["dismissed", "done"]) assert.match(read("app.js"), new RegExp(`setOnboarding\\("${state}"\\)\\.catch\\(onboardingError\\)`));
}

// B2: a missing Person is ordinary onboarding, while a failed server still offers Retry.
for (const status of [404, 500]) {
  const current = element(), fields = new Map();
  const view = { ...element(), querySelector: (s) => s === "#set-id-current" ? current : (fields.get(s) || (fields.set(s, element()), fields.get(s))) };
  const profile = evaluate("settings-profile.js", "mount", { ...config, esc: config.escape, window: {} });
  await profile.mount(view, { api: async (url) => {
    if (url === "/v1/network/mycard") return { name: "Ana" };
    throw Object.assign(Error("request failed"), { status });
  } });
  assert.match(current.innerHTML, status === 404 ? /no identities claimed/ : /Couldn't load identities/);
  if (status === 500) assert.equal(typeof current.retry, "function");
}

class Field {
  constructor(selector, value = "") { this.selector = selector; this.type = "text"; this.value = value; this.classList = { contains: (c) => c === "on" && this.on || c === "agent-mode" && this.mode }; }
  matches(selector) { return selector.split(", ").includes(this.selector); }
}
class Group extends EventTarget {
  constructor(key, fields) { super(); this.dataset = { group: key }; this.fields = fields; this.marker = { hidden: true }; this.open = false; }
  querySelectorAll() { return this.fields; }
  querySelector() { return this.marker; }
}
const wire = (group) => config.wireDirty({ querySelectorAll: () => [group] });
const save = (group, selector) => { const event = new Event("config-saved"); event.detail = { selector }; group.dispatchEvent(event); };
const change = (group) => group.dispatchEvent(new Event("input"));

// B3: each successful save rebases only its form, including two saves in one disclosure.
for (const [name, first, second] of [["talk", ".agent-talk", ".agent-board"], ["runtime", ".env-secret-name", ".env-network"]]) {
  const a = new Field(first, "saved"), b = new Field(second, "saved");
  const group = new Group(name, [a, b]); wire(group);
  a.value = "new"; b.value = "draft"; change(group); save(group, first);
  assert.equal(group.marker.hidden, false); assert.equal(b.value, "draft");
  group.open = true; group.open = false; assert.equal(b.value, "draft");
  b.value = "saved"; change(group); assert.equal(group.marker.hidden, true);
}
{
  const start = read("agents.js").indexOf("  const post = async (path, payload, noteEl) => {");
  const end = read("agents.js").indexOf('\n\n  body.querySelectorAll(".agent-goal")', start);
  const talk = new Field(".agent-talk", "no"), board = new Field(".agent-board", "no");
  const group = new Group("talk", [talk, board]); wire(group);
  talk.value = board.value = "yes"; change(group);
  const CustomEvent = class extends Event { constructor(type, options) { super(type); this.detail = options.detail; } };
  const post = new Function("apiPost", "body", "note", "CustomEvent", `${read("agents.js").slice(start, end)}\nreturn post;`)(async () => ({}), { querySelector: () => group }, noop, CustomEvent);
  await post("/v1/agents/talk", { talk: ["owner"] });
  assert.equal(group.marker.hidden, false, "real post handler must not mark board edits saved");
  board.value = "no"; change(group); assert.equal(group.marker.hidden, true);
  const secretName = new Field(".env-secret-name"), secretValue = new Field(".env-secret-value"), hosts = new Field(".env-hosts"), existing = new Field(".env-secret", "TEST");
  const runtime = new Group("runtime", [secretName,secretValue,hosts,existing]);
  runtime.querySelectorAll = (selector) => selector.startsWith("input") ? runtime.fields : runtime.fields.filter((el)=>el.matches(selector));
  wire(runtime); secretName.value="TEST";secretValue.value="synthetic input";hosts.value="example.test";change(runtime);
  const seal = new Function("apiPost", "body", "note", "CustomEvent", `${read("agents.js").slice(start,end)}\nreturn post;`)(async()=>({name:"TEST"}),{},noop,CustomEvent);
  await seal("/v1/agents/secrets",{name:"TEST",value:"synthetic input"},{closest:()=>runtime});
  assert.equal(secretValue.value,"");assert.equal(hosts.value,"example.test");assert.equal(runtime.marker.hidden,false);
  // the envelope of an agent whose sandbox is always on has no sandbox box: what was saved is shown as saved
  for (const boxed of [true, false]) {
    const none = new Field(".env-network", "none"), open = new Field(".env-network", "open"), lists = new Field(".env-hosts");
    const writes = new Field(".env-writes", "/srv/build/"), sandbox = new Field(".env-sandbox"), row = { hidden: false };
    const fields = [none, open, lists, writes, ...(boxed ? [sandbox] : [])];
    const form = new Group("runtime", fields); let said = "";
    form.querySelectorAll = (selector) => selector.startsWith("input") ? fields : fields.filter((el) => el.matches(selector));
    form.querySelector = (selector) => selector === ".env-hosts-row" ? row : fields.find((el) => el.matches(selector)) || (selector.startsWith(".env-") ? null : form.marker);
    wire(form); writes.value = "/srv/build"; change(form);
    const answer = { envelope: { envelope: { network: "none", hosts: [], write_paths: ["/srv/build"], secrets: [], sandbox: true } } };
    const keep = new Function("apiPost", "body", "note", "CustomEvent", `${read("agents.js").slice(start, end)}\nreturn post;`)(async () => answer, {}, (_, text) => { said = text; }, CustomEvent);
    assert.ok(await keep("/v1/agents/envelope", {}, { closest: () => form }), said);
    assert.equal(said, ""); assert.equal(none.checked, true); assert.equal(open.checked, false); assert.equal(row.hidden, true);
    assert.equal(form.marker.hidden, true, "what was saved is no longer marked unsaved");
    if (boxed) assert.equal(sandbox.checked, true);
  }
}

// B4/B5: every path into a lock flip uses the same synchronous scrub; credential routes stay mounted.
{
  const paintSource = fn("app.js", "paintVault");
  for (const hash of ["#/apikeys", "#/settings/keys", "#/integrations/phone", "#/integrations/apps", "#/spend", "#/monitor", "#/settings/costs", "#/settings/health", "#/settings/vault", "#/privacy", "#/desk", "#/agents", "#/network"]) {
    let cleared = false, routed = 0, notified = 0;
    const button = { classList: { add: noop, remove: noop } };
    const deps = { view: { replaceChildren: () => { cleared = true; } }, typedHere: false, toast: noop, location: { hash }, route: () => routed++,
      vaultButton: button, bodyCache: new Map(), configurationVaultChanged: () => notified++, refreshChips: noop,
      askVaultChanged: async () => {}, document: { querySelectorAll: () => [] }, confirmOverlay: { hidden: true } };
    const paint = new Function(...Object.keys(deps), `let vaultLocked=false;${paintSource}\nreturn paintVault;`)(...Object.values(deps));
    paint({ locked: true }); assert.equal(notified, 1, hash);
    const privatePage = ["#/desk", "#/agents"].includes(hash);
    assert.equal(cleared, privatePage, hash); assert.equal(routed, Number(privatePage), hash);
  }
  const privateRegion = element(), issued = { value: "synthetic one-time credential" }, draft = { value: "half typed" };
  privateRegion.innerHTML = "private title and count";
  config.watchVault(privateRegion, () => privateRegion.replaceChildren());
  const epoch = config.vaultEpoch(); config.configurationVaultChanged({ locked: true });
  assert.equal(privateRegion.innerHTML, ""); assert.equal(config.vaultEpoch(), epoch + 1);
  assert.equal(issued.value, "synthetic one-time credential"); assert.equal(draft.value, "half typed");
  // a page that never loaded, or whose refresh fails, stops no other's
  let after = 0; const broken = element(); broken.innerHTML = "private";
  config.watchVault(null, noop);
  config.watchVault(broken, () => { throw Error("no such region"); });
  config.watchVault(element(), () => { after++; });
  config.configurationVaultChanged({ locked: true });
  assert.equal(after, 1); assert.equal(broken.innerHTML, "");
  // noticed by the poll: an unlock keeps what is being typed, a lock never does
  // (`loose`: words their page doesn't keep by itself, unlike a task's note)
  for (const [locked, loose] of [[true, true], [true, false], [false, true]]) {
    let cleared = false, told = 0;
    const deps = { view: { replaceChildren: () => { cleared = true; } }, toast: () => told++, location: { hash: "#/tend" }, route: noop,
      vaultButton: { classList: { add: noop, remove: noop } }, bodyCache: new Map(), configurationVaultChanged: noop, refreshChips: noop,
      askVaultChanged: async () => {}, document: { querySelectorAll: () => [] }, confirmOverlay: { hidden: true } };
    const paint = new Function(...Object.keys(deps), `let vaultLocked=${!locked},typedHere=true,typedLoose=${loose};${paintSource}\nreturn paintVault;`)(...Object.values(deps));
    paint({ locked, seconds_remaining: 60 }, true);
    assert.equal(cleared, locked); assert.equal(told, Number(locked && loose));
  }
  privateRegion.isConnected = false;
  config.configurationVaultChanged({ locked: false });
  for (const [file, selector] of [["spend.js", "#spend-body"], ["monitor.js", "usageHost"], ["settings-privacy.js", "#vault-card"]]) {
    assert.ok(read(file).includes(`watchVault(${selector.startsWith("#") ? `view.querySelector("${selector}")` : selector}`));
  }
  const response = pending(); let calls = 0;
  const api = new Function("fetch", "apiPath", "vaultEpoch", `${fn("app.js", "api")}\nreturn api;`)(async () => {
    calls++; return calls === 1 ? response.promise : { ok: true, json: async () => ({ locked: true }) };
  }, (p) => p, config.vaultEpoch);
  const readPrivate = api("/v1/agents"); config.configurationVaultChanged({ locked: true });
  response.resolve({ ok: true, json: async () => ({ private: "must not arrive" }) });
  assert.deepEqual(await readPrivate, { locked: true }); assert.equal(calls, 2);
}

// B6: every non-adapter source exposes last import, progress, failure details and Retry.
for (const entry of imports.IMPORTS.filter((e) => !e.adapter)) {
  const key = imports.importStatusKey(entry);
  const html = imports.importStatusLine(entry, { last: { [key]: { ts: "2026-12-31", summary: { imported: 2 } } }, interpreting: { [key]: { pending: 3, failed: 1, error: { error: "<failed>" } } } });
  assert.match(html, /last import/); assert.match(html, /imp-interp/); assert.match(html, /imp-retry-failed/); assert.match(html, /&lt;failed&gt;/);
  assert.match(imports.importStatusLine(entry, {}), /imp-interp/, "polling needs a slot even before interpretation starts");
}

// B7/B8: execute the actual global handlers with a replaceable status node and real dirty baselines.
{
  const action = new Field(".agent-mode"), taint = new Field("#agent-taint");
  action.mode = true; action.on = true; action.classList.toggle = (_c, on) => { action.on = on; }; action.dataset = { class: "read", mode: "auto" }; action.parentElement = { querySelectorAll: () => [action] };
  taint.type = "checkbox"; taint.checked = true;
  const actions = new Group("global-actions", [action]), outside = new Group("global-outside", [taint]); wire(actions); wire(outside);
  action.dispatchEvent = () => change(actions); taint.dispatchEvent = () => change(outside);
  const preset = {dataset:{preset:"Current"},dispatchEvent:()=>change(actions)};
  let status = { hidden: true }, current;
  const fields = { "#agent-taint": taint, "#agent-rules-save": {}, "#agent-per-day": { value: "25" }, "#agent-per-task": { value: "60" } };
  const body = { querySelector: (s) => s === "#agent-rules-note" ? status : fields[s] || null,
    querySelectorAll: (s) => s === ".agent-mode" ? [action] : s === "[data-group]" ? [actions, outside] : s === ".agent-preset" ? [preset] : [] };
  // Module state is private, so evaluate the handler block with the same enclosing values.
  const text = read("agents.js"); const start = text.indexOf('  const rulesNote = body.querySelector("#agent-rules-note");');
  const end = text.indexOf('  const rename =', start);
  const data = { policy: { modes: { read: "auto" } }, presets: [{name:"Current",policy:{modes:{read:"auto"},taint_guard:true}}] };
  new Function("body", "data", "confirmDanger", "post", "note", "paint", text.slice(start, end))(
    body, data, async () => false, async (_p, payload) => ({ stored: payload.policy }), (el, message) => { el.textContent = message; el.hidden = false; }, () => { current = status; status = { hidden: true }; });
  action.onclick(); assert.equal(actions.marker.hidden, true, "clicking the selected mode is not an edit");
  await preset.onclick(); assert.equal(actions.marker.hidden,true);assert.equal(outside.marker.hidden,true);
  taint.checked = false; change(outside); await taint.onchange(); assert.equal(outside.marker.hidden, true, "cancel restores the baseline");
  await fields["#agent-rules-save"].onclick();
  assert.equal(status.hidden, false); assert.match(status.textContent, /^Saved/); assert.notEqual(status, current);
}

// B9/B10: independent visible errors, and a visit-setting retry never rebuilds pairing output.
{
  const subject = evaluate("integrations.js", "initHelpers,paintPlugins,paintPair", { ...config, loadError });
  const children = new Map();
  const host = { ...element(), querySelector: (s) => children.get(s) || (children.set(s, element()), children.get(s)) };
  subject.initHelpers({ api: async (url) => { if (url === "/v1/plugins") return { plugins: [] }; throw Error("offline"); } });
  await subject.paintPlugins(host);
  for (const id of ["ember-catalog-error", "ember-peer-error"]) {
    assert.ok(host.innerHTML.indexOf(`id="${id}"`) < host.innerHTML.indexOf('<details class="ember-catalog">'));
    assert.equal(typeof children.get(`#${id}`).retry, "function");
  }
  assert.ok(errors.includes("ember catalog")); assert.ok(errors.includes("embers on the other node"));
  let call = 0;
  subject.initHelpers({ api: async () => { if (++call === 1) throw Error("offline"); return { automations: [{key:"visits_finalize",calendar_alone:false}] }; } });
  subject.paintPair(host, { visitRule: true });
  assert.doesNotMatch(host.innerHTML, /id="pair-calendar-alone"/, "no unwired checkbox while loading");
  const out = host.querySelector("#pair-out"); out.innerHTML = "synthetic pairing QR";
  await tick(); await host.querySelector("#pair-rule").retry();
  assert.equal(out.innerHTML, "synthetic pairing QR");
  assert.equal(typeof host.querySelector("#pair-calendar-alone").onchange, "function");
  subject.initHelpers({ api: async () => ({automations:[]}) });
  subject.paintPair(host, {visitRule:true}); await tick();
  assert.match(host.querySelector("#pair-rule").innerHTML, /does not support/);
}

// B11/B12: reserved object properties are unknown routes, and the intentionally external handoff stays external.
for (const part of ["toString", "constructor", "__proto__", "valueOf"]) for (const page of ["settings", "integrations"]) assert.equal(config.configurationRoute(`#/${page}/${part}`).part, part);
for (const file of ["CLAUDE.md", "architecture.md"]) assert.doesNotMatch(fs.readFileSync(path.join(root, file), "utf8"), /docs\/ux-settings-integrations\.md/);

// A2/A9: statuses fail independently, respect the vault, and the search uses everyday vocabulary.
{
  const result = new Map();
  await settings.loadDirectoryStates(async (url) => {
    if (url === "/v1/version") return { current: "1.2.3" };
    if (url === "/v1/vault" || url === "/v1/agents") return { locked: true };
    if (url === "/v1/settings/automations") return { llm_configured:false, automations:[{enabled:true,llm:true},{enabled:true,last_failed_at:"today"}] };
    if (url === "/v1/llm/spend") throw Error("vault locked");
    return {};
  }, (key, state, attention) => result.set(key, {state,attention}));
  assert.equal(result.get("privacy").state, "Vault locked"); assert.equal(result.get("system").state, "v1.2.3");
  assert.equal(result.has("costs"), false); assert.equal(result.get("connections").state, "Unlock to see connections");
  assert.match(result.get("background").state, /1 failed.*1 waiting/);
  const field = element(), output = element();
  config.wireSearch({querySelector:(s)=>s === "input[type=search]" ? field : output}, settings.SETTINGS.map(([id,name,_group,words])=>({name,words,href:`#/settings/${id}`})), (rows)=>config.directoryRows(rows || []));
  for (const [term, part] of [["delete","privacy"],["backup","privacy"],["money","costs"],["photo day finalize","background"],["trip reconcile","background"]]) {
    field.value=term; field.oninput(); assert.ok(output.innerHTML.includes(`#/settings/${part}`), term);
  }
  field.value="no such setting";field.oninput();assert.match(output.innerHTML, /No matches.*Open the directory/);
  assert.equal(index.connectionCatalog().find((r)=>r.id === "calendar").group, "Mail, calendars & messages");
  const away = index.connectedRows({ai:{},imports:{llm_delegated:true}}).find((r)=>r.id === "ai");
  assert.equal(away.attention, false); assert.match(away.state, /other node/);
  assert.equal(index.connectedRows({ai:{},slack:{channels:[{name:"Slack",channel:{status:"no_tokens"}}]}})[0].id,"ai");
}

// A8: both legacy mounts and their new route hosts opt into the same wrapping/hidden contract.
{
  for (const file of ["peering.js", "monitor.js", "keys.js", "network.js", "spend.js"]) assert.match(read(file), /export async function mount\(view, helpers\) \{\n  view.classList.add\("configuration"\)/);
  for (const part of ["devices", "health"]) assert.ok(read("app.js").includes(`${part}:`));
  const css = read("app.css");
  assert.match(css, /\.configuration #llm-scope, \.configuration #mon-tabs \{ flex-wrap: wrap/);
  assert.match(css, /\.configuration #peering-nodes select \{[^}]*min-width: 0/);
  assert.match(css, /\.configuration \[hidden\][^}]*display: none !important/);
}

// A10: Cancel leaves the draft alive; accepting navigation explicitly discards it.
{
  const group = new Group("actions", [new Field(".action", "saved")]); wire(group);
  const host = { querySelector: () => group.marker.hidden ? null : group.marker };
  let asked = 0;
  assert.equal(await config.leaveConfiguration(host, () => { asked++; }), true); assert.equal(asked, 0);
  group.fields[0].value = "draft"; change(group);
  assert.equal(await config.leaveConfiguration(host, async () => false), false); assert.equal(group.fields[0].value,"draft");
  assert.equal(await config.leaveConfiguration(host, async () => true), true);
  const route = fn("app.js", "route");
  for (const from of ["#/agents/ag_demo/access", "#/agents/rules"]) for (const to of ["#/agents/ag_demo/setup", "#/settings", "#/about"]) for (const accept of [false,true]) {
    const location = {hash:to}, history = {state:{hearthloomIndex:1},replaceState(state,_title,url){this.state=state;location.hash=url;},pushState(state,_title,url){this.state=state;location.hash=url;}};
    let rendered = 0;
    const deps = {location,history,view:host,leaveConfiguration:config.leaveConfiguration,confirmDanger:async()=>accept,
      renderAgents:()=>rendered++,renderSettings:()=>rendered++,renderAbout:()=>rendered++};
    const run = new Function(...Object.keys(deps), `let renderedHash=${JSON.stringify(from)},renderedIndex=2,leavingConfiguration=false,approvedDestination=null;${route}\nreturn route;`)(...Object.values(deps));
    await run();assert.equal(location.hash,accept ? to : from);assert.equal(rendered,Number(accept));
  }
}
console.log("A2, A8–A10 and B1–B12 regression contracts passed.");

// Exercise the mounted accounting and connected-app views, including a response that crosses relock.
{
  const body = element(), controls = element();
  const view = { ...element(), querySelector: (s) => s === "#spend-body" ? body : s === "#spend-controls" ? controls : null };
  const request = pending(); let first = true;
  const spend = evaluate("spend.js", "mount,load", { ...config, loadError, window: { addEventListener: noop } });
  await spend.mount(view, { api: async () => { if (first) { first = false; throw Error("vault locked"); } return request.promise; } });
  const inflight = spend.load(view);
  body.innerHTML = "a private Ask question";
  config.configurationVaultChanged({ locked: true });
  assert.equal(body.innerHTML, ""); assert.match(body.textContent, /Unlock/);
  request.resolve({ cells: [{ private: "must not render" }] }); await inflight;
  assert.equal(body.innerHTML, "", "a pre-lock spend response cannot paint after the scrub");
  body.isConnected = false;
}
{
  const list = element(), choices = element(), issued = element(), heading = element(), draft = element();
  issued.value = "synthetic new key"; draft.value = "half typed";
  let writes = 0, html = "", offline = false;
  const children = new Map([["[data-connections-list]", list]]);
  const host = { ...element(), get innerHTML(){return html;},set innerHTML(value){writes++;html=value;},
    querySelector:(s)=>children.get(s) || null,
    querySelectorAll:(s)=>s === ".conn-comps" ? [choices] : [],
    appendChild:noop,prepend:(el)=>{if(el.className === "conn-locked") children.set(".conn-locked",el);},
  };
  const localErrors = [];
  const localRegion = async (target,_name,draw) => {try {await draw();} catch {localErrors.push(target);} };
  const connections = evaluate("connections.js", "mount,state", { ...config, region:localRegion,
    document:{createElement:element},seesSection:()=>"",wireSees:noop });
  await connections.mount(host,{api:async(url)=>{
    if (offline) throw Error("offline");
    return url === "/v1/agents" ? {locked:false,compartment_choices:{}} : {connections:[]};
  }});
  connections.state.made = {connection:{name:"Private connection"}}; connections.state.open = true;
  for(const [s,el] of [[".conn-made",issued],[".conn-made > b",heading],[".conn-form",draft]]) children.set(s,el);
  list.innerHTML="Private connection and 9 items";choices.innerHTML="Private project";
  const before=writes;config.configurationVaultChanged({locked:true});
  assert.equal(writes,before);assert.equal(list.innerHTML,"");assert.equal(choices.innerHTML,"");
  assert.equal(heading.textContent,"Connection created");assert.equal(issued.value,"synthetic new key");assert.equal(draft.value,"half typed");
  offline=true;config.configurationVaultChanged({locked:false});await tick();
  assert.equal(localErrors.length,1);assert.notEqual(localErrors[0],host,"failed unlock reload must leave the issued credential mounted");
  assert.equal(writes,before);host.isConnected=false;
}
console.log("Mounted vault-region and stale-accounting-response tests passed.");

{
  const rust = fs.readFileSync(path.join(root,"crates/hearthloom-daemon/src/consolidate.rs"),"utf8");
  const catalog = rust.slice(rust.indexOf("pub const AUTOMATIONS"),rust.indexOf("pub const FREQUENCIES"));
  const words = settings.SETTINGS.find(([id])=>id === "background")[3].toLowerCase();
  for(const match of catalog.matchAll(/label: "([^"]+)"/g)) {
    assert.ok(match[1].toLowerCase().split(/\s+/).every((word)=>words.includes(word)),match[1]);
  }
  assert.deepEqual(Object.keys(passes.PASS_COPY).sort(),passes.PASS_GROUPS.flatMap(([,keys])=>keys).sort());
  const waiting=[{enabled:true,llm:true},{enabled:true,llm:true}];
  assert.equal(passes.groupWait(waiting,{llm_configured:false}),"Waiting for AI provider");
  assert.equal(passes.groupWait([...waiting,{enabled:false}],{llm_configured:false}),"");
  assert.doesNotMatch(read("app.css"), /(?:agent-field|label:has\(\.env-network\)) \{ display: (?:flex|grid) !important/);
}

for (const part of ["constructor", "toString", "__proto__"]) {
  const detail = element(), view = { ...element(), querySelector:()=>detail };
  const integrations = evaluate("integrations.js", "mount", {...config,...index,loadError,focusHeading:noop,configurationRoute:()=>({part})});
  await integrations.mount(view,{});
  assert.match(view.innerHTML,/Connection not found/);assert.doesNotMatch(detail.innerHTML,/Couldn't load|function/);
  const page = evaluate("settings.js", "mount", {...config,...index,...passes,focusHeading:noop,configurationRoute:()=>({part})});
  await page.mount(view,{});assert.match(view.innerHTML,/Setting not found/);
}
assert.match(read("app.css"), /\.searchbar input, \.configuration input/);
assert.match(read("app.css"), /\.searchbar select, \.configuration select/);
assert.match(read("app.js"), /hearthloomIndex: renderedIndex \}, "", location\.hash \? hash : location\.href/);
console.log("Reserved-route rendering and shared-field styling contracts passed.");

{
  const field={...element(),focus(){this.focused=true;}},link={getAttribute:()=>"#/settings"},results={...element(),querySelector:()=>link};
  config.wireSearch({querySelector:(s)=>s === "input[type=search]" ? field : results},[{name:"Privacy",href:"#/settings/privacy"}],()=>"Directory");
  field.value="missing";field.oninput();let prevented=false;link.onclick({preventDefault(){prevented=true;}});
  assert.equal(prevented,true);assert.equal(field.value,"");assert.equal(field.focused,true);assert.equal(results.innerHTML,"Directory");
  let state;
  const anchor={getAttribute:()=>"#/settings/costs",querySelector:()=>state,insertBefore:(el)=>{state=el;},lastElementChild:{}};
  config.updateDirectoryState({querySelectorAll:()=>[anchor]},{href:"#/settings/costs",state:"$3 this month"});
  assert.equal(state.textContent,"$3 this month");assert.equal(state.className,"");
  config.updateDirectoryState({querySelectorAll:()=>[anchor]},{href:"#/settings/costs",state:"Needs attention",attention:true});
  assert.equal(state.className,"needs-attention");
}
console.log("Empty-search recovery and in-place directory state updates passed.");
