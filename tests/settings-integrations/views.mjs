// Offline view contracts; the browser reviewer checks geometry and computed styles.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const assets = path.join(root, "crates/hearthloom-daemon/assets");
const read = (name) => fs.readFileSync(path.join(assets, name), "utf8");
const source = (name) => read(name).replace(/^import .*?;\n/gms, "").replace(/^export /gm, "");
const evaluate = (file, names, deps = {}) => new Function(...Object.keys(deps), `${source(file)}\nreturn {${names}};`)(...Object.values(deps));
const words = await import(pathToFileURL(path.join(assets, "words.js")).href);
const supervision = evaluate("supervision.js", "loadError,zoneHead,decisions,jobCard,ownerChecks,preview,decisionLine", words);
const config = evaluate("configuration.js", "escape,configurationRoute,heading,directoryRows,updateDirectoryState,wireDirty,disclosure,region,wireSearch,watchVault,vaultEpoch,configurationVaultChanged,unsavedConfiguration,leaveConfiguration", supervision);
const imports = evaluate("integration-imports.js", "IMPORTS,importId,importStatusKey,importCard", {esc: config.escape});
const index = evaluate("integrations-index.js", "connectionCatalog,connectedRows,overviewHTML,mountIndex", {...config,...imports,esc:config.escape});
const passes = evaluate("settings-background.js", "PASS_COPY,PASS_GROUPS,passState,passRow", {...config,esc:config.escape});
const settings = evaluate("settings.js", "SETTINGS,settingsDirectory,mount", {...config,...index,...passes});
const access = evaluate("agent-access.js", "effectiveRules,actionSummary,accessSummary,retainGroups,restoreGroups", {esc: config.escape});

const old = {
  "#/settings": ["settings", ""], "#/integrations": ["integrations", ""],
  "#/integrations/slack": ["integrations", "slack"],
  "#/settings#settings-list": ["settings", "background"],
  "#/settings#set-profile-card": ["settings", "profile"],
  "#/settings#set-id-current": ["settings", "profile"],
  "#/settings#set-owned": ["settings", "ownership"],
  "#/settings#set-owned-card": ["settings", "ownership"],
  "#/settings#set-telemetry-card": ["settings", "diagnostics"],
  "#/settings#set-newuser": ["settings", "setup"],
};
for (const [anchor, part] of Object.entries({"int-anthropic":"ai","int-embeddings":"embeddings","int-gmail":"gmail","int-calendar":"calendar","int-channels":"slack","int-pair":"phone","int-hearthfs":"hearthfs","int-agents":"access","int-imports":"imports","int-plugins":"embers","int-vehicles":"vehicles"})) {
  old[`#/integrations#${anchor}`] = ["integrations", part];
  old[`#/integrations?section=${anchor}`] = ["integrations", part];
}
for (const [url, [page,part]] of Object.entries(old)) assert.deepEqual(config.configurationRoute(url), {page,part,search:""}, url);
assert.equal(config.configurationRoute("#/settings?q=crash%20reports").search, "crash reports");
assert.equal(config.configurationRoute("#/integrations?tab=slack").part, "slack");
assert.equal(config.configurationRoute("#/integrations/%ZZ").part, "");
assert.equal(config.configurationRoute("#/unrelated"), null);
assert.match(read("agents.js"), /location.replace\("#\/integrations\/apps"\)/);
assert.match(read("app.js"), /split\(\/\[\?\#\]\/\)/);

const catalog = index.connectionCatalog();
assert.equal(imports.IMPORTS.length, 16);
assert.equal(new Set(catalog.map((r) => r.href)).size, catalog.length);
for (const e of imports.IMPORTS) {
  const id = imports.importId(e);
  assert.ok(catalog.some((r) => r.href === `#/integrations/imports/${id}`), e.name);
  assert.match(imports.importCard(e,0,{},[],"local",{}), new RegExp(config.escape(e.name).replace(/[.*+?^${}()|[\]\\]/g,"\\$&")));
}
const rust = fs.readFileSync(path.join(root, "crates/hearthloom-daemon/src/consolidate.rs"), "utf8");
const keys = [...rust.matchAll(/key: "([a-z_]+)",\n\s+label:/g)].map((m) => m[1]);
assert.deepEqual([...passes.PASS_GROUPS.flatMap(([,keys]) => keys)].sort(), keys.sort());
assert.equal(keys.length,15);
for (const [, , , words] of settings.SETTINGS) assert.ok(words.length);
assert.equal(settings.SETTINGS.length,11);
let onSearch; const search = {value:"",addEventListener:(_,fn)=>{onSearch=fn;}}, searchResults={innerHTML:""};
config.wireSearch({querySelector:(s)=>s === "input[type=search]" ? search : searchResults},catalog,(matches)=>config.directoryRows(matches || []));
search.value="MCP";onSearch();assert.match(searchResults.innerHTML,/#\/integrations\/apps/);
search.value="Obsidian";onSearch();assert.match(searchResults.innerHTML,/#\/integrations\/imports\/markdown/);
search.value="no such option";onSearch();assert.match(searchResults.innerHTML,/No matches/);

for (const key of keys) {
  const html = passes.passRow({key,label:key,enabled:true,frequency:"daily",llm:true,tier:"medium"}, {llm_configured:true,frequencies:["cycle","daily","weekly","monthly"]});
  for (const control of ["auto-enabled","auto-freq","auto-tier","auto-run"]) assert.ok(html.includes(control));
}
const base = {enabled:true,llm:true};
for (const [a, llm, expected] of [[{...base,running:true},false,"Running"],[{...base,enabled:false},false,"Paused"],[base,false,"Waiting for AI provider"],[base,true,"Scheduled"],[{...base,last_failed_at:"now"},true,"Failed"],[{...base,scheduled_here:false},true,"Not scheduled on this node"]]) assert.equal(passes.passState(a,llm),expected);
assert.match(passes.passRow({...base,key:"daily_digest",label:"Digest",frequency:"daily"}, {llm_configured:false,frequencies:["daily"]}), /Can't run here without an AI provider/);

// Ignore controls inside closed details or an inactive agent tab, as a browser does.
function visible(html) {
  const stack = [{tag:"root",visible:true,content:true}];
  let text = "", controls = 0;
  for (const token of html.match(/<(?:[^>"']|"[^"]*"|'[^']*')*>|[^<]+/g) || []) {
    if (!token.startsWith("<")) { if (stack.at(-1).content) text += ` ${token}`; continue; }
    if (token.startsWith("</")) {
      const tag = token.match(/^<\/(\w+)/)?.[1];
      const at = stack.findLastIndex((n) => n.tag === tag);
      if (at > 0) stack.splice(at);
      continue;
    }
    const tag = token.match(/^<(\w+)/)?.[1];
    if (!tag) continue;
    const parent = stack.at(-1);
    const shown = (parent.content || parent.tag === "details" && parent.visible && tag === "summary")
      && !/\shidden(?:\s|>|=)/.test(token) && !/data-agent-tab="(?!access)[^"]+"/.test(token);
    if (shown && ["a","button","input","select","textarea","summary"].includes(tag)) controls++;
    if (!["input","br","hr","img","meta","link"].includes(tag)) stack.push({tag,visible:shown,content:shown && (tag !== "details" || /\sopen(?:\s|>)/.test(token))});
  }
  return {words:text.replace(/&(?:#\d+|#x[0-9a-f]+|[a-z]+);/gi,"x").trim().split(/\s+/).filter(Boolean).length,controls};
}
const directory = visible(`<h1>Settings</h1><label>Find a setting<input type="search"></label>${settings.settingsDirectory()}`);
assert.ok(directory.words <= 200);
assert.ok(directory.controls - 1 <= 15);
const states = {privacy:"Vault locked",ai:"Not set up",background:"8 waiting for an AI provider · 1 failed",devices:"1 peer · Last sync 1/1/2027",costs:"$12.34 this month",system:"Update available",connections:"8 connections · 2 need attention"};
const populatedDirectory = visible(`<h1>Settings</h1><label>Find a setting<input type="search"></label>${settings.settingsDirectory(settings.SETTINGS.map(([id,name,group])=>({name,group,href:`#/settings/${id}`,state:states[id]})))}`);
assert.ok(populatedDirectory.words<=200);assert.equal(populatedDirectory.controls,directory.controls);

const demo = {
  ai:{active:true,active_provider:"anthropic"}, embeddings:{active:true},
  gmail:{mailboxes:[{address:"demo@example.test",watch:{state:"watching",last_check:"2026-12-30T12:00:00Z"}}]},
  slack:{channels:[{name:"Slack",channel:{status:"paired",problem:{tokens:true},host:{name:"Demo"},last_sent:null}}]},
  apps:{connections:[{name:"ChatGPT",last_used_at:"2026-12-30T12:00:00Z"}]},
  embers:{plugins:[{name:"Presence",enabled:true,running:true}]},
  keys:{keys:[{name:"paired device",last_used_at:"2026-12-30T12:00:00Z"}]},
  imports:{last:{openai:{ts:"2026-12-30T12:00:00Z"}}},
};
const connected = index.connectedRows(demo);
assert.equal(connected[0].name,"Slack");
assert.ok(!index.connectedRows({}).length, "unconfigured services aren't connections");
assert.equal(index.connectedRows({apps:{locked:true,connections:[{name:"Private"}]}})[0].name,"Apps using Hearthloom");
assert.doesNotMatch(index.overviewHTML(index.connectedRows({apps:{locked:true,connections:[{name:"Private"}]}})), /Private/);
const overview = visible(`<h1>Integrations</h1><a>Add a connection</a>${index.overviewHTML(connected)}<a>API access & activity</a><a>Devices & sync</a>`);
assert.ok(overview.words <= 300); assert.ok(overview.controls <= 20);
assert.match(index.overviewHTML([...connected,...connected]), /More connections/);
assert.ok(!index.connectedRows({calendar:{client:true,client_source:"shared"}}).length, "an unused shared client is not a connection");
assert.equal(index.connectedRows({calendar:{client:true,client_source:"own"}})[0].attention,true);
assert.equal(index.connectedRows({imports:{interpreting:{openai:{pending:3}},llm_blocked:true}})[0].attention,true);
assert.equal(index.connectedRows({imports:{interpreting:{openai:{pending:3}},llm_delegated:true}})[0].host,"Your always-on node");
assert.equal(index.connectedRows({apps:{connections:[{name:"Test",last_used_at:"now"}]}})[0].success,null,"activity isn't a successful operation");
const errors = [], list = {innerHTML:""};
const indexHost = {isConnected:true,innerHTML:"",querySelector:(s)=>s === ".connected-list" ? list : {appendChild:(el)=>errors.push(el)}};
const indexWithDOM = evaluate("integrations-index.js", "mountIndex", {...config,...imports,esc:config.escape,
  document:{createElement:()=>({isConnected:true,innerHTML:"",querySelector:()=>({})})}});
await indexWithDOM.mountIndex(indexHost,{api:async(path)=>{if(path === "/v1/keys") throw Error("offline");return {};}});
assert.match(list.innerHTML,/Set up AI/);
assert.doesNotMatch(list.innerHTML,/No connections yet/);
assert.equal(errors.filter((e)=>e.innerHTML.includes("Couldn't load")).length,1);

assert.match(index.overviewHTML([{...connected[0],name:'<img src="x">'}]), /&lt;img/);

const policy = {modes:{read:"auto",write_record:"ask",communicate:"ask",schedule:"ask",spend:"never",files:"ask",web:"ask",friends:"never",other:"ask"},taint_guard:true,tasks_per_day:25,actions_per_task:60};
const entry = {agent:{id:"ag_demo",name:"Research assistant",harness:"claude_code",enabled:true,config:{workdir:"/work/research"}},depth:"full",charter:{},
  clearance:{memory:"none",says:"reads no memories",talk:["owner"],boards:[],sees:{label:"notes, tasks and goals",kinds:[],undecided:[]}},
  overrides:{modes:{web:"auto"}},envelope:{workdir:"/work/research",envelope:{network:"open",sandbox:false},enforcement:{sandbox:false,notes:[]}}};
const body={innerHTML:"",querySelectorAll:()=>[],querySelector:()=>null};
const target={querySelector:()=>body,classList:{add(){}},innerHTML:""};
const deps={...supervision,drawJobs:(_,draw)=>draw(),...config,...access,seesSection:()=>"",wireSees(){},connectionsSection:()=>"",wireConnections(){},wireLog(){},wireComms(){},memorySection:()=>"",wireMemory(){},tasksSection:()=>"",wireTasks(){},turnTo:()=>false,esc:config.escape,linked:config.escape,marked:config.escape,CSS:{escape:(s)=>s}};
const agent = new Function(...Object.keys(deps),"target",`${source("agents.js")}\nreturn {agentCard,rules,paint,state:(d)=>{data=d;view=target;routePath="ag_demo/access";ui.openAgent="ag_demo";}};`)(...Object.values(deps),target);
agent.state({policy,classes:Object.keys(policy.modes),presets:[],catalog:[],agents:[entry],elsewhere:[],errors:[],roster:{agents:[{id:"ag_demo",name:entry.agent.name}]},node:{name:"Demo"},run_secrets:[],boards:[],messages:[]});
const agentHTML=agent.agentCard(entry);
const accessCounts=visible(`<h1>Agents</h1><a>All agents</a><a>Decisions</a><nav><a>Overview</a><a>Tasks</a><a>Messages</a><a>Memory</a><a>Access & rules</a><a>Setup</a></nav>${agentHTML}`);
assert.ok(accessCounts.words<=250,JSON.stringify(accessCounts));assert.ok(accessCounts.controls<=20,JSON.stringify(accessCounts));
for(const key of ["record","sees","talk","runtime","actions"]) assert.match(agentHTML,new RegExp(`data-group="${key}"`));
assert.match(agentHTML,/all-agent rules/);assert.match(agentHTML,/Unrestricted network/);assert.match(agentHTML,/sandbox not enforced/);
assert.equal(access.effectiveRules(entry,policy).modes.web,"auto");
assert.equal(access.effectiveRules(entry,policy).tasks_per_day,25);
assert.match(access.accessSummary({...entry,overrides:{taint_guard:false}},policy,[],"Demo"),/safeguard is off/);
assert.match(access.accessSummary({...entry,stopped:{reach:"External turn may continue"}},policy,[],"Demo"),/Stopped[\s\S]*External turn/);
assert.equal((agent.rules().match(/data-group=/g)||[]).length,3);

// Input nodes survive disclosure toggles and a different group's save; no storage is involved.
class Group extends EventTarget {
  constructor(key) {super();this.dataset={group:key};this.open=false;this.field={type:"text",value:"saved",classList:{contains:()=>false}};this.dirty={hidden:true};}
  querySelectorAll(selector){return selector.includes("input")?[this.field]:[];}
  querySelector(){return this.dirty;}
}
const g=new Group("record"); const host={querySelectorAll:()=>[g]};
config.wireDirty(host);
g.field.value="unsaved";g.dispatchEvent(new Event("input"));assert.equal(g.dirty.hidden,false);
g.open=true;g.dispatchEvent(new Event("toggle"));g.open=false;g.dispatchEvent(new Event("toggle"));assert.equal(g.field.value,"unsaved");assert.equal(g.dirty.hidden,false);
const kept=access.retainGroups(host);assert.equal(kept[0].node,g);
let restored;const fresh={dataset:{group:"record"},querySelector:()=>null,replaceWith:(node)=>{restored=node;}};
access.restoreGroups({querySelectorAll:()=>[fresh]},kept);assert.equal(restored,g);assert.equal(restored.field.value,"unsaved");
config.wireDirty(host);g.field.value="saved";g.dispatchEvent(new Event("input"));assert.equal(g.dirty.hidden,true,"rewiring doesn't replace a draft's baseline");
g.field.value="new saved";g.dispatchEvent(new Event("config-saved"));assert.equal(g.dirty.hidden,true);
let retry;const errorHost={isConnected:true,innerHTML:"",querySelector:()=>({set onclick(fn){retry=fn;}})};
await config.region(errorHost,"connections",async()=>{throw Error("offline");});assert.match(errorHost.innerHTML,/Couldn't load connections/);assert.equal(typeof retry,"function");
for(const name of ["configuration","settings-profile","settings-background","settings-privacy","integrations-index","integration-imports","agent-access"]) assert.ok(fs.readFileSync(path.join(root,"crates/hearthloom-daemon/src/dashboard.rs"),"utf8").includes(`"${name}.js"`));
assert.match(read("app.css"),/\.configuration \[hidden\].*display: none !important/);
assert.match(read("integration-imports.js"),/containDialog\(dialog/);
console.log(`Settings: ${populatedDirectory.words} words with state (${directory.words} before checks); ${directory.controls-1} controls + search.`);
console.log(`Integrations (8 connected fixtures): ${overview.words} words; ${overview.controls} controls.`);
console.log(`Access & rules: ${accessCounts.words} words; ${accessCounts.controls} controls.`);
console.log("Routes, all settings/imports/passes, truthful states, escaping, locked apps, drafts and retry contracts passed.");
