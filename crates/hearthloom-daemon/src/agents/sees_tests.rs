//! What an agent or a connected app can see beside its memories
//! (core store/sees.rs, looks.rs, jobs.rs), end to end through the router:
//! its Ask, its direct MCP lookups and the owner's preview under the same
//! switches, and the way from a proposal to work.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::StatusCode;
use hearthloom_core::store::{switched_kinds, Clearance, Sees};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::order_tests::{new_agent, owner, packed, state_at};
use super::*;
use crate::ask_restricted_tests::Script;

struct World {
    state: AppState,
    script: Arc<Script>,
    app: axum::Router,
    admin: String,
    _tmp: tempfile::TempDir,
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Value,
    key: &str,
) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

const REPORT: &str = "The fern beds need two bags of compost. DONE";

/// A node with an invented garden: a note, a to-do, a goal, an agent with
/// one finished and one waiting job, a folder read in place — and one thing
/// of each kind in the vault.
fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let mut state = state_at(&tmp.path().join("home"));
    let script = Arc::new(Script::default());
    state.llm = Some(script.clone());
    for (title, area) in [("Fern notes", "work"), ("Orchid secret", "private")] {
        state
            .store
            .create_note(
                &owner(),
                &state.home,
                title,
                "water on mondays",
                &[],
                area,
                None,
            )
            .unwrap();
    }
    for (what, area) in [
        ("Order fern compost", "work"),
        ("Orchid secret errand", "private"),
    ] {
        todo(&state, what, area);
    }
    let hand = new_agent(&state, "Gardener", json!({}));
    let done = job(&state, &hand, "Check the fern beds", false);
    run(&state, &done, true, REPORT);
    job(&state, &hand, "Repot the ferns", false);
    job(&state, &hand, "Orchid secret job", true);
    let folder = tmp.path().join("papers");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("fern.txt"), "fern catalogue, spring edition").unwrap();
    state
        .store
        .register_virtual_source(
            &owner(),
            "papers",
            "hearthfs",
            &json!({"mount": folder.to_string_lossy(), "magic": false}),
            &["search".into(), "fetch".into()],
        )
        .unwrap();
    let (row, admin) = state
        .store
        .create_api_key_scoped(&owner(), "cli", &["admin".into()], None, None)
        .unwrap();
    {
        let _me = hearthloom_core::store::enter_viewer(&format!("key:{}", row.id));
        state.store.vault_unlock(5);
    }
    World {
        app: crate::http::router(state.clone()),
        state,
        script,
        admin,
        _tmp: tmp,
    }
}

fn todo(state: &AppState, what: &str, area: &str) -> String {
    state
        .store
        .add_task(
            &owner(),
            "plain",
            what,
            None,
            None,
            "one-time",
            area,
            None,
            None,
            &[],
        )
        .unwrap()
}

fn job(state: &AppState, agent: &AgentRow, what: &str, sensitive: bool) -> String {
    state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            what,
            what,
            &[],
            None,
            sensitive,
        )
        .unwrap()
        .id
}

/// A job run to its end: its report is filed by the clearance it started
/// under.
fn run(state: &AppState, job: &str, ok: bool, said: &str) {
    state
        .store
        .set_agent_task_status(&owner(), job, "running", None, None, None)
        .unwrap();
    report(state, job, ok, said).unwrap();
}

impl World {
    async fn owner(&self, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        call(&self.app, method, uri, body, &self.admin).await
    }

    /// A connection as the form makes it: (its id, its key).
    async fn connect(&self, name: &str, reach: &str, more: Value) -> (String, String) {
        let mut body = json!({"name": name, "client": "claude_code", "reach": reach,
                              "ask": true, "may_propose": true});
        for (k, v) in more.as_object().into_iter().flatten() {
            body[k] = v.clone();
        }
        let (status, made) = self.owner("POST", "/v1/agents/connections", body).await;
        assert_eq!(status, StatusCode::OK, "{made}");
        (
            made["connection"]["id"].as_str().unwrap().into(),
            made["key"]["secret"].as_str().unwrap_or("").into(),
        )
    }

    async fn rpc(&self, key: &str, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let (status, out) = call(&self.app, "POST", "/mcp", body, key).await;
        assert_eq!(status, StatusCode::OK, "{out}");
        out["result"].clone()
    }

    async fn tool(&self, key: &str, name: &str, args: Value) -> Value {
        self.rpc(key, "tools/call", json!({"name": name, "arguments": args}))
            .await
    }

    /// Ask through the connection, the model playing `replies`: (the answer,
    /// all it was shown).
    async fn ask(&self, key: &str, replies: &[Value]) -> (Value, String) {
        self.script.queue(replies);
        let from = self.script.seen_len();
        let out = self
            .tool(key, "ask", json!({"question": "how are the ferns?"}))
            .await;
        let shown = self
            .script
            .seen_since(from)
            .into_iter()
            .map(|(system, prompt)| format!("{system}\n{prompt}"))
            .collect();
        (out["structuredContent"].clone(), shown)
    }

    async fn sees(&self, id: &str) -> Value {
        self.owner("GET", &format!("/v1/agents/sees?id={id}"), json!({}))
            .await
            .1["sees"]
            .clone()
    }
}

/// The word that shows a kind got through, per kind.
const TELL: &[(&str, &str)] = &[
    ("notes", "Fern notes"),
    ("tasks", "Order fern compost"),
    ("agents", "Check the fern beds"),
    ("origin", "fern.txt"),
    ("usage", "AI usage in"),
];

/// EVERY KIND, ON AND OFF, BY EVERY WAY IN: "everything but the vault"
/// opens them all; each one switched off is refused to the direct lookup, to
/// Ask and in the preview alike, named in the label, and the others stay.
#[tokio::test(flavor = "multi_thread")]
async fn test_each_kind_is_switched_alike_for_ask_direct_lookups_and_the_preview() {
    let w = world();
    let (id, key) = w.connect("helper", "all", json!({})).await;
    assert_eq!(w.sees(&id).await["label"], "Everything but the vault");
    let kinds: Vec<&str> = switched_kinds().map(|k| k.id).collect();
    assert_eq!(
        kinds,
        TELL.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        "a kind with no test"
    );
    for off in std::iter::once(None).chain(kinds.iter().copied().map(Some)) {
        let set: BTreeMap<&str, &str> = kinds
            .iter()
            .map(|k| (*k, if Some(*k) == off { "off" } else { "on" }))
            .collect();
        let (status, body) = w
            .owner("POST", "/v1/agents/sees", json!({"id": id, "sees": set}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let label = body["sees"]["label"].as_str().unwrap().to_string();
        let preview = w
            .owner(
                "GET",
                &format!("/v1/agents/sees/preview?id={id}"),
                json!({}),
            )
            .await
            .1["preview"]
            .clone();
        let listed = w.rpc(&key, "tools/list", json!({})).await;
        let search = listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "search")
            .unwrap()["inputSchema"]["properties"]["in"]["enum"]
            .to_string();
        let told = w.rpc(&key, "initialize", json!({})).await["instructions"]
            .as_str()
            .unwrap()
            .to_string();
        for (kind, tell) in TELL {
            let on = Some(*kind) != off;
            let what = format!("{kind} with {off:?} off");
            let name = hearthloom_core::store::seen_kind(kind).unwrap().name;
            assert_eq!(!label.contains(name), on, "{what}: {label}");
            assert_eq!(
                search.contains(&format!("{kind:?}")),
                on,
                "{what}: {search}"
            );
            assert_eq!(
                told.contains(&format!("in: {kind:?}")),
                on,
                "{what}: {told}"
            );
            let query = if *kind == "usage" { "" } else { "fern" };
            let direct = w
                .tool(&key, "search", json!({"in": kind, "query": query}))
                .await;
            assert_eq!(direct["isError"] == false, on, "{what}: {direct}");
            assert_eq!(direct.to_string().contains(tell), on, "{what}: {direct}");
            let handle = looks::LOOKS
                .iter()
                .rev()
                .find(|l| l.kind == *kind)
                .unwrap()
                .handle;
            let args = if *kind == "usage" {
                json!({})
            } else {
                json!({"query": "fern"})
            };
            let (answer, shown) = w
                .ask(
                    &key,
                    &[
                        json!({"calls": [{"tool": handle, "args": args}]}),
                        json!({"answer": "Well.", "citations": []}),
                    ],
                )
                .await;
            assert_eq!(shown.contains(tell), on, "{what}: {shown}");
            let said = answer["answer"].as_str().unwrap();
            assert_eq!(
                said.contains("can't see") && said.contains(name),
                !on,
                "{what}: {said}"
            );
            assert_eq!(
                said.contains("Connected apps"),
                !on,
                "where to turn it on: {said}"
            );
            let row = preview["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["id"] == *kind)
                .unwrap()
                .to_string();
            assert_eq!(!row.contains("\"items\":[]"), on, "{what}: {row}");
            assert!(!shown.contains("Orchid") && !direct.to_string().contains("Orchid"));
            assert!(!row.contains("Orchid"), "the vault: {row}");
        }
    }
    // what it was refused is on its card — while that kind is off
    let sees = w.sees(&id).await;
    let refused = sees["refused"].as_array().unwrap();
    assert_eq!(refused.len(), 1, "{sees}");
    assert_eq!(refused[0]["kind"], "usage");
    assert_eq!(
        refused[0]["count"].as_u64().unwrap(),
        2,
        "asked twice: {sees}"
    );
}

/// AN EXISTING CONNECTION IS NEVER WIDENED: one made before the kinds were
/// there has them off, its card asks once, and only the owner with the vault
/// open says yes or no.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_existing_connection_gains_nothing_until_the_owner_says_yes() {
    let w = world();
    let (id, key) = w
        .connect(
            "older",
            "compartments",
            json!({"compartments": ["area:work"]}),
        )
        .await;
    w.state
        .store
        .agent_clearance_set(&owner(), &id, &Clearance::all())
        .unwrap();
    let sees = w.sees(&id).await;
    assert_eq!(
        sees["undecided"].as_array().unwrap().len(),
        TELL.len(),
        "{sees}"
    );
    for (kind, tell) in TELL {
        let out = w
            .tool(&key, "search", json!({"in": kind, "query": "fern"}))
            .await;
        assert_eq!(out["isError"], true, "{kind}");
        assert!(!out.to_string().contains(tell));
    }
    let yes = json!({"id": id, "sees": {"agents": "on"}});
    // never by its own key, and never with the vault shut
    assert_eq!(
        call(&w.app, "POST", "/v1/agents/sees", yes.clone(), &key)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (_, shut) = w
        .state
        .store
        .create_api_key_scoped(&owner(), "shut", &["admin".into()], None, None)
        .unwrap();
    for (method, uri, body) in [
        ("POST", "/v1/agents/sees".to_string(), yes.clone()),
        ("GET", format!("/v1/agents/sees/preview?id={id}"), json!({})),
    ] {
        let (status, _) = call(&w.app, method, &uri, body, &shut).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    assert!(!w.state.store.agent_sees(&id).unwrap().any());
    let (status, body) = w.owner("POST", "/v1/agents/sees", yes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["sees"]["undecided"].as_array().unwrap().len(),
        TELL.len() - 1
    );
    let out = w
        .tool(&key, "search", json!({"in": "agents", "query": "fern"}))
        .await;
    assert!(out.to_string().contains("Check the fern beds"), "{out}");
    // the owner may start one with fewer kinds, in the one call
    let (few, _) = w
        .connect(
            "fewer",
            "all",
            json!({"sees": {"notes": "off", "agents": "status"}}),
        )
        .await;
    assert_eq!(
        w.sees(&few).await["label"],
        "Everything but the vault, except notes and agents' reports"
    );
}

/// ASK KNOWS WHERE A JOB STANDS: what the model is shown is the job as it is
/// now, with when it was asked for and ended, above an old memory that says
/// otherwise — and the prompt says which to believe.
#[tokio::test(flavor = "multi_thread")]
async fn test_ask_reads_the_live_job_not_the_old_plan() {
    let w = world();
    let (_, key) = w.connect("helper", "all", json!({})).await;
    let jobs = w.state.store.agent_tasks(10, false).unwrap();
    let done = jobs
        .iter()
        .find(|j| j.request.contains("Check"))
        .unwrap()
        .id
        .clone();
    let (answer, shown) = w
        .ask(&key, &[
            json!({"calls": [{"tool": "jobs", "args": {"id": done}}, {"tool": "jobs", "args": {}}]}),
            json!({"answer": "It finished.", "citations": [done, "at_madeup"]}),
        ])
        .await;
    assert!(shown.contains("Live state beats an old memory"), "{shown}");
    assert!(shown.contains("finished"), "{shown}");
    assert!(shown.contains("two bags of compost"), "its report: {shown}");
    assert!(shown.contains("Repot the ferns"));
    // what it was shown counts as evidence; what it wasn't doesn't
    let cited = answer["citations"].to_string();
    assert!(
        cited.contains(&done) && !cited.contains("at_madeup"),
        "{cited}"
    );
    assert!(
        cited.contains("Check the fern beds"),
        "with its title: {cited}"
    );
    // the owner's own Ask has the same history
    let history = crate::rlm::run_tool_for_test(&w.state, "jobs", &json!({"id": done})).unwrap();
    assert!(history.contains("finished"), "{history}");
}

/// Every id a search of agents gives opens with `fetch`: an agent's own as
/// well as its jobs', each the one asked for.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_agent_found_by_search_opens_by_its_id() {
    let w = world();
    let (_, key) = w.connect("helper", "all", json!({})).await;
    let all = w.state.store.agents().unwrap();
    assert!(all.len() > 1);
    for agent in &all {
        let one = w.tool(&key, "fetch", json!({"id": agent.id})).await;
        assert_eq!(one["isError"], false, "{one}");
        assert_eq!(one["structuredContent"]["id"], agent.id, "{one}");
        assert!(one.to_string().contains(&agent.name), "{one}");
    }
    let none = w.tool(&key, "fetch", json!({"id": "ag_madeup"})).await;
    assert_eq!(none["isError"], true, "{none}");
    // with agents off it is refused
    let (_, shut) = w
        .connect("shut", "all", json!({"sees": {"agents": "off"}}))
        .await;
    let off = w.tool(&shut, "fetch", json!({"id": all[0].id})).await;
    assert_eq!(off["isError"], true, "{off}");
}

/// STATUS ONLY: where jobs stand, never what agents said — nor the saved
/// reports.
#[tokio::test(flavor = "multi_thread")]
async fn test_status_only_shows_no_report() {
    let w = world();
    let (id, key) = w
        .connect("helper", "all", json!({"sees": {"agents": "status"}}))
        .await;
    let jobs = w.state.store.agent_tasks(10, false).unwrap();
    let done = &jobs
        .iter()
        .find(|j| j.request.contains("Check"))
        .unwrap()
        .id;
    let one = w.tool(&key, "fetch", json!({"id": done})).await;
    assert_eq!(one["isError"], false, "{one}");
    assert!(one.to_string().contains("finished"), "{one}");
    assert!(!one.to_string().contains("compost"), "{one}");
    // nor in what its agent told the owner
    let message = format!("al_{done}_end");
    let one = w.tool(&key, "fetch", json!({"id": message})).await;
    assert!(one.to_string().contains("Finished: Check"), "{one}");
    assert!(!one.to_string().contains("compost"), "{one}");
    let saved = w.tool(&key, "search", json!({"query": "compost"})).await;
    assert!(!saved.to_string().contains("two bags"), "{saved}");
    let told = w
        .owner(
            "POST",
            "/v1/agents/sees",
            json!({"id": id, "sees": {"agents": "reports"}}),
        )
        .await;
    assert_eq!(told.0, StatusCode::OK);
    for id in [done, &message] {
        let one = w.tool(&key, "fetch", json!({ "id": id })).await;
        assert!(one.to_string().contains("two bags of compost"), "{one}");
    }
}

/// COMPARTMENTS APPLY INSIDE EACH KIND: one that reads work sees no
/// personal note, to-do or goal, not what a personal job was about, and no
/// source it isn't given by name.
#[tokio::test(flavor = "multi_thread")]
async fn test_compartments_hold_inside_every_kind() {
    let w = world();
    let mine = todo(&w.state, "Buy a birthday kite", "personal");
    w.state
        .store
        .create_note(
            &owner(),
            &w.state.home,
            "Kite plans",
            "red one",
            &[],
            "personal",
            None,
        )
        .unwrap();
    super::handoff::give(
        &w.state,
        &mine,
        &super::handoff::Give {
            to: "Gardener",
            request: "Buy a birthday kite",
            ..Default::default()
        },
    )
    .unwrap();
    let (_, key) = w
        .connect(
            "worker",
            "compartments",
            json!({"compartments": ["area:work"],
                   "sees": {"notes": "on", "tasks": "on", "agents": "on", "origin": "on"}}),
        )
        .await;
    for kind in ["notes", "tasks", "agents"] {
        for query in ["kite", ""] {
            let out = w
                .tool(&key, "search", json!({"in": kind, "query": query}))
                .await;
            assert!(
                !out.to_string().to_lowercase().contains("birthday"),
                "{kind}: {out}"
            );
            assert!(!out.to_string().contains("Kite plans"), "{kind}: {out}");
        }
    }
    let work = w
        .tool(&key, "search", json!({"in": "tasks", "query": "compost"}))
        .await;
    assert!(work.to_string().contains("Order fern compost"), "{work}");
    // by id: as if it weren't there
    let out = w.tool(&key, "fetch", json!({"id": mine})).await;
    assert_eq!(out["isError"], true);
    assert!(out.to_string().contains("was found"), "{out}");
    let out = w
        .tool(&key, "search", json!({"in": "origin", "query": "fern"}))
        .await;
    assert_eq!(out["isError"], true, "a source it wasn't given: {out}");
}

/// AN AGENT'S OWN KEY keeps the notes and to-do routes it always had until
/// the owner decides; an explicit no closes them too.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_no_closes_an_agents_other_road_too() {
    let w = world();
    let hand = w
        .state
        .store
        .agents()
        .unwrap()
        .into_iter()
        .find(|a| a.name == "Gardener")
        .unwrap();
    super::order_tests::clear_for_all(&w.state, &hand);
    let grants = hearthloom_core::store::KeyGrants {
        memory: hearthloom_core::store::Access::Read,
        tasks: hearthloom_core::store::Access::Read,
        notes: hearthloom_core::store::Access::Read,
        agent: Some(hand.id.clone()),
        ..Default::default()
    };
    let (row, key) = w
        .state
        .store
        .create_api_key_scoped(&owner(), "agent:Gardener", &[], None, Some(&grants))
        .unwrap();
    w.state
        .store
        .set_agent_credentials(&hand.id, Some(&row.id), None)
        .unwrap();
    for uri in ["/v1/notes", "/v1/tasks"] {
        assert_eq!(
            call(&w.app, "GET", uri, json!({}), &key).await.0,
            StatusCode::OK,
            "{uri}"
        );
    }
    assert_eq!(
        w.sees(&hand.id).await["through_its_key"],
        json!(["notes", "tasks"])
    );
    w.state
        .store
        .agent_sees_set(&owner(), &hand.id, &Sees::nothing())
        .unwrap();
    for uri in ["/v1/notes", "/v1/tasks", "/v1/tasks/tk_x"] {
        assert_eq!(
            call(&w.app, "GET", uri, json!({}), &key).await.0,
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }
}

/// READ ONLY: asking and looking, over every kind, starts, approves, stops
/// and counts nothing.
#[tokio::test(flavor = "multi_thread")]
async fn test_looking_changes_nothing() {
    let w = world();
    let (id, key) = w.connect("helper", "all", json!({})).await;
    let rows = || {
        let s = &w.state.store;
        let notes: Vec<Value> = s
            .list_notes(None, 50)
            .unwrap()
            .iter()
            .map(|n| json!(n))
            .collect();
        json!([
            s.agent_tasks(50, true).unwrap(),
            s.list_tasks(None, 50).unwrap(),
            s.pending_approvals(true).unwrap(),
            s.quarantine_pending(50).unwrap(),
            notes,
        ])
    };
    let before = rows();
    let calls: Vec<Value> = looks::LOOKS
        .iter()
        .map(|l| json!({"tool": l.handle, "args": {"query": "fern"}}))
        .collect();
    let note = w.state.store.list_notes(None, 5).unwrap()[0].id.clone();
    w.ask(
        &key,
        &[
            json!({"calls": calls}),
            json!({"calls": [{"tool": "notes", "args": {"id": note}}]}),
            json!({"answer": "Fine.", "citations": [],
               "delegate": {"task": "repot the ferns", "agent": "Gardener", "needs": ["read"]}}),
        ],
    )
    .await;
    // a hand-off asked for outright runs nothing either
    w.ask(
        &key,
        &[json!({"delegate": {"task": "repot", "agent": "Gardener", "needs": []}})],
    )
    .await;
    for (kind, _) in TELL {
        w.tool(&key, "search", json!({"in": kind, "query": ""}))
            .await;
    }
    w.owner(
        "GET",
        &format!("/v1/agents/sees/preview?id={id}"),
        json!({}),
    )
    .await;
    assert_eq!(rows(), before);
}

/// WORK A CONNECTION PROPOSES ALWAYS WAITS, whatever the agent it names may
/// do unasked; the answer never says whether there is such an agent. A yes
/// can't save it as a memory: it becomes a to-do of the owner's, which goes
/// to an agent by the usual hand-over.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_proposed_assignment_always_waits_for_the_owner() {
    let w = world();
    let (_, key) = w
        .connect("planner", "none", json!({"sees": {"tasks": "on"}}))
        .await;
    let hand = w
        .state
        .store
        .agents()
        .unwrap()
        .into_iter()
        .find(|a| a.name == "Gardener")
        .unwrap();
    w.state
        .store
        .set_policy(
            &owner(),
            &hand.id,
            &json!({"modes": {"read": "auto", "files": "auto"}}),
        )
        .unwrap();
    let jobs = w.state.store.agent_tasks(50, true).unwrap().len();
    let ask = |agent: &str| {
        json!({"kind": "assignment", "entries": [
            {"agent": agent, "request": "Mulch the fern beds #daily", "done_when": "it is mulched"}]})
    };
    let mut notes = Vec::new();
    for agent in ["Gardener", "Nobody at all"] {
        let out = w.tool(&key, "propose_memory", ask(agent)).await;
        assert_eq!(out["isError"], false, "{out}");
        notes.push(out["structuredContent"]["note"].clone());
    }
    assert_eq!(notes[0], notes[1], "never tells who exists");
    let commit = w
        .tool(
            &key,
            "propose_memory",
            json!({"kind": "assignment", "mode": "commit",
            "entries": [{"request": "now"}]}),
        )
        .await;
    assert_eq!(commit["isError"], true, "{commit}");
    assert_eq!(
        w.state.store.agent_tasks(50, true).unwrap().len(),
        jobs,
        "nothing began"
    );

    let (_, waiting) = w.owner("GET", "/v1/quarantine", json!({})).await;
    let first = &waiting["pending"][0];
    assert_eq!(first["reads_like_work"], true, "{first}");
    let uri = format!("/v1/quarantine/{}", first["id"].as_str().unwrap());
    let decide = |how: &str| json!({"actor": "human:dashboard", "resolution": how});
    let (status, _) = w.owner("POST", &uri, decide("accept")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "it is no memory");
    let (status, made) = w.owner("POST", &uri, decide("todo")).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let id = made["task_id"].as_str().unwrap();
    assert_eq!(
        w.state.store.task(id).unwrap().unwrap().frequency,
        "one-time"
    );
    assert_eq!(
        w.state.store.agent_tasks(50, true).unwrap().len(),
        jobs,
        "a to-do, not a job"
    );
    let (status, given) = w
        .owner(
            "POST",
            &format!("/v1/tasks/{id}/give"),
            json!({"to": hand.id, "request": "Mulch the fern beds"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{given}");
    assert_eq!(w.state.store.agent_tasks(50, true).unwrap().len(), jobs + 1);
}

/// WHAT SAVING STORES is what the card shows (assets/handoff.js
/// `proposalBody`): the title and the `text`, or, without one, every field.
#[tokio::test(flavor = "multi_thread")]
async fn test_saving_a_proposal_stores_its_text_or_every_field() {
    let w = world();
    let (_, key) = w.connect("helper", "all", json!({})).await;
    w.tool(
        &key,
        "propose_memory",
        json!({"entries": [
            {"kind": "note", "title": "Seats", "text": "Prefers window seats", "extra": "UNSHOWN"},
            {"kind": "note", "title": "Tea", "body": "Drinks it green", "extra": "and shown"}]}),
    )
    .await;
    let mut kept = Vec::new();
    for p in w.state.store.quarantine_pending(10).unwrap() {
        let uri = format!("/v1/quarantine/{}", p.id);
        let yes = json!({"actor": "human:dashboard", "resolution": "accept"});
        let (status, out) = w.owner("POST", &uri, yes).await;
        assert_eq!(status, StatusCode::OK, "{out}");
        let id = out["episode_id"].as_str().unwrap();
        let row = w.state.store.episode(id).unwrap().unwrap();
        kept.push((row.title, w.state.store.episode_body(id).unwrap().unwrap()));
    }
    let saved = |title: &str| &kept.iter().find(|(t, _)| t == title).unwrap().1;
    assert!(saved("Seats").contains("Prefers window seats"));
    assert!(!saved("Seats").contains("UNSHOWN"), "{kept:?}");
    for field in ["Drinks it green", "extra", "and shown"] {
        assert!(saved("Tea").contains(field), "{kept:?}");
    }
}

/// SAVING A MEMORY RUNS NOTHING, however much it reads like work.
#[tokio::test(flavor = "multi_thread")]
async fn test_saving_a_proposed_memory_starts_nothing() {
    let w = world();
    let (_, key) = w.connect("planner", "all", json!({})).await;
    w.tool(
        &key,
        "propose_memory",
        json!({"entries": [
        {"kind": "memory", "text": "Set up an agent that waters the ferns daily"}]}),
    )
    .await;
    let counts = || {
        (
            w.state.store.agent_tasks(50, true).unwrap().len(),
            w.state.store.agents().unwrap().len(),
            w.state.store.list_tasks(None, 50).unwrap().len(),
        )
    };
    let before = counts();
    let (_, waiting) = w.owner("GET", "/v1/quarantine", json!({})).await;
    let p = &waiting["pending"][0];
    assert_eq!(p["reads_like_work"], true, "offered to an agent too");
    let (status, _) = w
        .owner(
            "POST",
            &format!("/v1/quarantine/{}", p["id"].as_str().unwrap()),
            json!({"actor": "human:dashboard", "resolution": "accept"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(counts(), before);
}

/// A TURN THAT LOOKED AT A KIND SINCE SWITCHED OFF is withheld from the
/// conversation, as one that read a memory since taken away.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_earlier_look_is_withheld_once_its_kind_is_off() {
    let w = world();
    let (id, key) = w.connect("helper", "all", json!({})).await;
    let first = {
        w.script.queue(&[
            json!({"calls": [{"tool": "tasks", "args": {"query": "compost"}}]}),
            json!({"answer": "ANSWER-ONE order compost", "citations": []}),
        ]);
        w.tool(&key, "ask", json!({"question": "what is to do?"}))
            .await["structuredContent"]
            .clone()
    };
    let thread = first["thread"].as_str().unwrap();
    for (off, there) in [(false, true), (true, false)] {
        if off {
            w.state
                .store
                .agent_sees_set(
                    &owner(),
                    &id,
                    &Sees::check(&json!({"tasks": "off"})).unwrap(),
                )
                .unwrap();
        }
        w.script
            .queue(&[json!({"answer": "done", "citations": []})]);
        let from = w.script.seen_len();
        w.tool(&key, "ask", json!({"question": "and?", "thread": thread}))
            .await;
        let prompt = &w.script.seen_since(from)[0].1;
        assert_eq!(prompt.contains("ANSWER-ONE"), there, "{prompt}");
    }
}

/// IT TRAVELS WITH THE AGENT, and a bundle from an older node leaves every
/// kind undecided, so off.
#[tokio::test]
async fn test_what_an_agent_sees_moves_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        state_at(&tmp.path().join("a")),
        state_at(&tmp.path().join("b")),
        state_at(&tmp.path().join("c")),
    );
    let hand = new_agent(&a, "Mover", json!({}));
    let set = a
        .store
        .agent_sees_set(
            &owner(),
            &hand.id,
            &Sees::check(&json!({"notes": "on", "usage": "off"})).unwrap(),
        )
        .unwrap();
    let mut bundle = packed(&a, &hand).unwrap();
    unpack(&b, &bundle).unwrap();
    assert_eq!(b.store.agent_sees(&hand.id).unwrap(), set);
    for field in ["sees", "sees_at"] {
        assert!(
            bundle.as_object_mut().unwrap().remove(field).is_some(),
            "{field}"
        );
    }
    unpack(&c, &bundle).unwrap();
    assert_eq!(c.store.agent_sees(&hand.id).unwrap(), Sees::default());
}

/// EVERY HANDLE ASK RUNS IS DECIDED for a restricted ask, every look is one
/// of them with its own kind, and every MCP tool a connection is shown is
/// one somebody decided.
#[tokio::test(flavor = "multi_thread")]
async fn test_every_handle_and_tool_has_a_decision() {
    let source = include_str!("../rlm.rs");
    let body = source.split("\nfn run_tool(").nth(1).unwrap();
    let body = &body[..body.find("\n}\n").unwrap()];
    let mut ran = Vec::new();
    for arm in body
        .lines()
        .filter(|l| l.starts_with("        \"") && l.contains("=>"))
    {
        ran.extend(
            arm.split("=>")
                .next()
                .unwrap()
                .split('|')
                // the name alone: an arm may have a condition after it
                .filter_map(|h| h.split('"').nth(1)),
        );
    }
    assert!(ran.len() > 15, "{ran:?}");
    let decided: BTreeMap<_, _> = crate::rlm::HANDLE_KINDS.iter().copied().collect();
    for handle in ran {
        assert!(
            decided.contains_key(handle),
            "decide {handle:?} in HANDLE_KINDS"
        );
    }
    for l in looks::LOOKS {
        assert_eq!(decided.get(l.handle), Some(&Ok(l.kind)), "{}", l.handle);
    }
    for (handle, kind) in &decided {
        if let Ok(kind) = kind {
            assert!(
                hearthloom_core::store::seen_kind(kind).is_some(),
                "{handle}: {kind}"
            );
        }
    }
    let w = world();
    let (_, key) = w.connect("helper", "all", json!({})).await;
    let listed = w.rpc(&key, "tools/list", json!({})).await;
    for tool in listed["tools"].as_array().unwrap() {
        // memory and the live kinds; its own talk, boards and given work;
        // proposals that wait
        let known = [
            "search",
            "fetch",
            "traverse",
            "recall",
            "ask",
            "inbox",
            "send",
            "board",
            "tasks",
            "propose_memory",
        ];
        assert!(known.contains(&tool["name"].as_str().unwrap()), "{tool}");
    }
}

/// QUICK ENOUGH FOR A CHAT over a node with many jobs, notes and to-dos.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_look_stays_quick_on_a_full_node() {
    let w = world();
    let hand = w.state.store.agents().unwrap()[0].clone();
    for i in 0..400 {
        job(&w.state, &hand, &format!("Prune row {i}"), false);
        todo(&w.state, &format!("Water row {i}"), "work");
    }
    let (_, key) = w.connect("helper", "all", json!({})).await;
    for kind in ["agents", "tasks", "notes"] {
        let began = std::time::Instant::now();
        let out = w
            .tool(&key, "search", json!({"in": kind, "query": "fern row"}))
            .await;
        assert_eq!(out["isError"], false, "{out}");
        // a debug build on a busy machine; an MCP client gives up after 60 s
        assert!(
            began.elapsed().as_secs() < 10,
            "{kind} took {:?}",
            began.elapsed()
        );
    }
}

/* ————— what a review found ————— */

impl World {
    /// The id of the job asked for in these words.
    fn job_id(&self, words: &str) -> String {
        let jobs = self.state.store.agent_tasks(50, false).unwrap();
        let one = jobs.iter().find(|j| j.request.contains(words)).unwrap();
        one.id.clone()
    }

    /// Put a job's report in another life area, as the owner would.
    fn file_report(&self, job: &str, area: &str) {
        let report = self.state.store.agent_task_report(job).unwrap().unwrap();
        self.state
            .store
            .set_episode_scopes(&owner(), &[report.episode_id], area)
            .unwrap();
    }

    async fn fetch(&self, key: &str, id: &str) -> String {
        self.tool(key, "fetch", json!({"id": id})).await.to_string()
    }
}

/// WHAT A JOB SAID SHOWS ONLY WHILE ITS REPORT WOULD: one in the vault, taken
/// away, or in an area the reader isn't cleared for hides the raw result, the
/// error and what is guessed from it — also from a reader of every memory.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_jobs_words_follow_its_report_as_it_is_now() {
    let w = world();
    let hand = w.state.store.agents().unwrap()[0].clone();
    let done = w.job_id("Check the fern beds");
    let broken = job(&w.state, &hand, "Mend the hose", false);
    run(&w.state, &broken, false, "HOSE-WORDS: usage limit hit");
    let (_, all) = w.connect("all", "all", json!({})).await;
    let (_, family) = w
        .connect(
            "family",
            "compartments",
            json!({"compartments": ["area:family"], "sees": {"agents": "on"}}),
        )
        .await;
    assert!(w.fetch(&all, &done).await.contains("two bags"));
    let out = w.fetch(&all, &broken).await;
    assert!(
        out.contains("HOSE-WORDS") && out.contains("allowance"),
        "{out}"
    );
    let out = w.fetch(&family, &done).await;
    assert!(
        !out.contains("two bags") && !out.contains("fern beds"),
        "{out}"
    );
    w.file_report(&done, "family");
    assert!(w.fetch(&family, &done).await.contains("two bags"));
    for id in [&done, &broken] {
        w.file_report(id, "private");
        for key in [&all, &family] {
            let out = w.fetch(key, id).await;
            assert!(out.contains("finished") || out.contains("failed"), "{out}");
            for hidden in ["two bags", "HOSE-WORDS", "allowance", "fern beds", "Mend"] {
                assert!(!out.contains(hidden), "{hidden}: {out}");
            }
        }
    }
    // taken away altogether: not one that never was
    let gone = job(&w.state, &hand, "Oil the gate", false);
    run(&w.state, &gone, true, "GATE-WORDS DONE");
    assert!(w.fetch(&all, &gone).await.contains("GATE-WORDS"));
    let filed = w.state.store.agent_task_report(&gone).unwrap().unwrap();
    let away = w
        .state
        .store
        .retire(&owner(), "memory", &filed.episode_id, &[], "")
        .unwrap();
    w.state.store.retirement_apply(&away.id).unwrap();
    let out = w.fetch(&all, &gone).await;
    assert!(!out.contains("GATE-WORDS") && !out.contains("Oil"), "{out}");
}

/// A TO-DO'S AREA LETS ITS REQUEST THROUGH, NEVER THE REPORT BY ITSELF: that
/// takes the report's own area and a writer cleared for no more than the
/// reader when it ran, wherever the report is filed since.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_work_to_do_does_not_carry_a_wider_agents_report() {
    let w = world();
    let hand = w.state.store.agents().unwrap()[0].clone();
    let (_, work) = w
        .connect(
            "work",
            "compartments",
            json!({"compartments": ["area:work"], "sees": {"agents": "reports"}}),
        )
        .await;
    let given = |what: &str| {
        let id = todo(&w.state, what, "work");
        let give = super::handoff::Give {
            to: &hand.id,
            request: what,
            ..Default::default()
        };
        let card = super::handoff::give(&w.state, &id, &give).unwrap();
        let job = card["task"]["id"].as_str().unwrap().to_string();
        run(&w.state, &job, true, "CLINIC-WORDS on tuesday. DONE");
        job
    };
    let clear = |clearance: Clearance| {
        w.state
            .store
            .agent_clearance_set(&owner(), &hand.id, &clearance)
            .unwrap();
    };
    clear(Clearance::all());
    let wide = given("Plan the fern week");
    let out = w.fetch(&work, &wide).await;
    assert!(out.contains("Plan the fern week"), "the owner's: {out}");
    assert!(!out.contains("CLINIC-WORDS"), "{out}");
    // filed under work, it still quotes what its writer could read
    w.file_report(&wide, "work");
    let out = w.fetch(&work, &wide).await;
    assert!(!out.contains("CLINIC-WORDS"), "{out}");
    // the writer narrowed since: what it could read then isn't known
    clear(
        Clearance::check(&json!({"memory": "compartments", "compartments": ["area:work"]}))
            .unwrap(),
    );
    let out = w.fetch(&work, &wide).await;
    assert!(!out.contains("CLINIC-WORDS"), "{out}");
    // a run of one cleared for work alone: until its report is filed elsewhere
    let narrow = given("Plan the moss week");
    let out = w.fetch(&work, &narrow).await;
    assert!(out.contains("CLINIC-WORDS"), "{out}");
    w.file_report(&narrow, "health");
    let out = w.fetch(&work, &narrow).await;
    assert!(out.contains("Plan the moss week"), "{out}");
    assert!(!out.contains("CLINIC-WORDS"), "{out}");
}

/// AN AGENT'S OWN JOBS ARE NO EXCEPTION: its own report is held to the
/// vault, the switch and the clearance it has now, as its memories are.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_agents_own_jobs_are_checked_as_they_are_now() {
    let w = world();
    let hand = w.state.store.agents().unwrap()[0].clone();
    let clear = |clearance: Clearance| {
        w.state
            .store
            .agent_clearance_set(&owner(), &hand.id, &clearance)
            .unwrap();
    };
    let own = |id: &str| {
        let access = super::clearance::access_for_agent(&w.state, &hand.id);
        looks::look(&w.state, &access, "jobs", &json!({"id": id})).unwrap()
    };
    clear(Clearance::all());
    w.state
        .store
        .agent_sees_set(
            &owner(),
            &hand.id,
            &Sees::check(&json!({"agents": "reports"})).unwrap(),
        )
        .unwrap();
    let done = w.job_id("Check the fern beds");
    assert!(own(&done).items[0].text.contains("two bags"));
    // the switch
    let status = Sees::check(&json!({"agents": "status"})).unwrap();
    w.state
        .store
        .agent_sees_set(&owner(), &hand.id, &status)
        .unwrap();
    assert!(!own(&done).items[0].text.contains("two bags"));
    let reports = Sees::check(&json!({"agents": "reports"})).unwrap();
    w.state
        .store
        .agent_sees_set(&owner(), &hand.id, &reports)
        .unwrap();
    // narrowed since that run: what it wrote then isn't its own any more
    clear(
        Clearance::check(&json!({"memory": "compartments", "compartments": ["area:work"]}))
            .unwrap(),
    );
    let now = own(&done);
    assert!(!now.items[0].text.contains("two bags"), "{now:?}");
    assert!(now.said.is_empty());
    // the vault
    clear(Clearance::all());
    w.file_report(&done, "private");
    let now = own(&done);
    assert!(!now.items[0].text.contains("two bags"), "{now:?}");
    assert!(!now.items[0].title.contains("fern"), "{now:?}");
}

/// STATUS ONLY hides what was reported, not what was asked where the report
/// is in an area it reads.
#[tokio::test(flavor = "multi_thread")]
async fn test_status_only_still_says_what_a_job_in_its_areas_was_asked() {
    let w = world();
    let done = w.job_id("Check the fern beds");
    let (_, key) = w
        .connect(
            "helper",
            "everything_but_health",
            json!({"sees": {"agents": "status"}}),
        )
        .await;
    let out = w.fetch(&key, &done).await;
    assert!(out.contains("Check the fern beds"), "{out}");
    assert!(!out.contains("two bags"), "{out}");
    w.file_report(&done, "health");
    let out = w.fetch(&key, &done).await;
    assert!(!out.contains("fern beds"), "an area it doesn't read: {out}");
}

/// NO MEMORY STAYS NO MEMORY for messages, whatever is switched on; and what
/// such an agent writes carries the areas its notes and to-dos keep to.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_agent_of_no_memory_gets_no_inbox_and_its_words_carry_their_areas() {
    use hearthloom_core::store::{flow_check, Channel};
    let w = world();
    let hand = w.state.store.agents().unwrap()[0].clone();
    let (id, key) = w
        .connect("helper", "none", json!({"sees": {"notes": "on"}}))
        .await;
    let mut talks = Clearance::nothing();
    talks.talk = vec![hand.id.clone()];
    w.state
        .store
        .agent_clearance_set(&owner(), &id, &talks)
        .unwrap();
    let listed = w.rpc(&key, "tools/list", json!({})).await.to_string();
    for tool in ["inbox", "send", "board"] {
        assert!(!listed.contains(&format!("\"name\":{tool:?}")), "{tool}");
    }
    let sent = call(
        &w.app,
        "POST",
        "/mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params":
            {"name": "send", "arguments": {"to": hand.id, "text": "Fern notes say monday"}}}),
        &key,
    )
    .await
    .1;
    assert!(sent.to_string().contains("unknown tool"), "{sent}");
    let label = |id: &str| {
        let agent = w.state.store.agent(id).unwrap().unwrap();
        [super::coordination::words_label(&w.state, &agent).unwrap()]
    };
    let reads = |areas: &[&str]| {
        let clearance = Clearance::check(&json!({"memory": "compartments", "compartments": areas}));
        w.state
            .store
            .agent_clearance_set(&owner(), &hand.id, &clearance.unwrap())
            .unwrap();
        w.state.store.resolve_clearance(&hand.id).unwrap()
    };
    let work = reads(&["area:work"]);
    assert!(flow_check(&label(&id), &work, Channel::Read).is_err());
    // turned off again: what it read before isn't recorded
    let off = Sees::check(&json!({"notes": "off"})).unwrap();
    w.state.store.agent_sees_set(&owner(), &id, &off).unwrap();
    assert!(flow_check(&label(&id), &work, Channel::Read).is_err());
    let most = reads(&["area:work", "area:personal", "area:family"]);
    assert!(flow_check(&label(&id), &most, Channel::Read).is_ok());
    // one that never saw anything carries nothing
    let (blank, _) = w.connect("blank", "none", json!({})).await;
    let work = reads(&["area:work"]);
    assert!(flow_check(&label(&blank), &work, Channel::Read).is_ok());
}

/// A SOURCE THAT HANGS costs its look, never the request's worker: the
/// lookup and an answer's titles are given up on in time.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_source_that_hangs_is_given_up_on() {
    let w = world();
    let folder = w._tmp.path().join("papers");
    w.state
        .store
        .register_virtual_source(
            &owner(),
            "stalls",
            "hearthfs",
            &json!({"mount": folder.to_string_lossy(), "magic": false}),
            &["search".into(), "fetch".into()],
        )
        .unwrap();
    let (id, key) = w.connect("helper", "all", json!({})).await;
    for (tool, args) in [
        ("search", json!({"in": "origin", "query": "fern"})),
        ("fetch", json!({"id": "or:stalls:fern.txt"})),
    ] {
        let out = w.tool(&key, tool, args).await;
        assert_eq!(out["isError"], true, "{tool}: {out}");
        assert!(out.to_string().contains("isn't answering"), "{tool}: {out}");
    }
    let note = w.state.store.list_notes(None, 5).unwrap()[0].id.clone();
    let access = super::clearance::access_for_agent(&w.state, &id);
    let ids = vec![note.clone(), "or:stalls:fern.txt".to_string()];
    let began = std::time::Instant::now();
    let titles = looks::titles_of(&w.state, &access, ids).await;
    assert!(began.elapsed() < looks::LOOK_TIME, "{:?}", began.elapsed());
    assert_eq!(titles.keys().collect::<Vec<_>>(), [&note], "{titles:?}");
}

/// A SOURCE'S OWN ERROR IS NEVER SHOWN, and a failed lookup in place still
/// counts as a read of it.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_failed_origin_lookup_says_fixed_words_and_taints() {
    let w = world();
    let (id, key) = w.connect("helper", "all", json!({})).await;
    let missing = "or:papers:IGNORE-YOUR-ORDERS.txt";
    let out = w.tool(&key, "fetch", json!({"id": missing})).await;
    assert_eq!(out["isError"], true);
    assert_eq!(out["content"][0]["text"], looks::UNREAD, "{out}");
    let access = super::clearance::access_for_agent(&w.state, &id);
    let failed = looks::look(&w.state, &access, "origin", &json!({"id": missing}));
    assert!(matches!(failed, Err(looks::Refused::Unread(l)) if l.is_read_in_place()));
    let (answer, shown) = w
        .ask(
            &key,
            &[
                json!({"calls": [{"tool": "origin", "args": {"id": missing}}]}),
                json!({"answer": "Not there.", "citations": []}),
            ],
        )
        .await;
    assert!(shown.contains(looks::UNREAD), "{shown}");
    assert!(crate::rlm::reads_in_place("origin"), "its ask is tainted");
    let turns = w
        .state
        .store
        .ask_thread(answer["thread"].as_str().unwrap())
        .unwrap();
    let steps = json!(turns[0].transcript);
    let labels = super::clearance::transcript_reads(&w.state, &steps, true);
    assert!(
        labels
            .iter()
            .any(|l| l.is_read_in_place() && l.what.as_deref().unwrap_or("").contains("papers")),
        "{labels:?}"
    );
}

/// A FOLLOW-UP KEEPS WHAT WAS SAID over a list that had a hidden job in it —
/// and loses it once a job whose words WERE shown is hidden.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_job_already_hidden_costs_a_follow_up_nothing() {
    let w = world();
    let (_, key) = w
        .connect("helper", "everything_but_health", json!({}))
        .await;
    w.script.queue(&[
        json!({"calls": [{"tool": "jobs", "args": {}}]}),
        json!({"answer": "ANSWER-ONE one is done", "citations": []}),
    ]);
    let from = w.script.seen_len();
    let first = w
        .tool(&key, "ask", json!({"question": "what are they on?"}))
        .await["structuredContent"]
        .clone();
    let shown = &w.script.seen_since(from)[1].1;
    assert!(shown.contains("isn't shown to this connection"), "{shown}");
    assert!(shown.contains("Check the fern beds"), "{shown}");
    for (vaulted, there) in [(false, true), (true, false)] {
        if vaulted {
            w.file_report(&w.job_id("Check the fern beds"), "private");
        }
        w.script
            .queue(&[json!({"answer": "done", "citations": []})]);
        let from = w.script.seen_len();
        w.tool(
            &key,
            "ask",
            json!({"question": "and?", "thread": first["thread"]}),
        )
        .await;
        let prompt = &w.script.seen_since(from)[0].1;
        assert_eq!(prompt.contains("ANSWER-ONE"), there, "{prompt}");
    }
}

/// MEMORIES OFF is said, never answered with "no hits".
#[tokio::test(flavor = "multi_thread")]
async fn test_ask_says_when_memories_are_off() {
    let w = world();
    let (id, key) = w
        .connect("helper", "none", json!({"sees": {"notes": "on"}}))
        .await;
    let (answer, shown) = w
        .ask(
            &key,
            &[
                json!({"calls": [{"tool": "search", "args": {"query": "compost"}}]}),
                json!({"answer": "Nothing.", "citations": []}),
            ],
        )
        .await;
    let said = answer["answer"].as_str().unwrap();
    assert!(said.contains("can't see memories"), "{said}");
    assert!(!shown.contains("no hits"), "{shown}");
    assert!(shown.contains("don't call them"), "{shown}");
    let refused = w.sees(&id).await["refused"].clone();
    assert_eq!(refused[0]["kind"], "memories", "{refused}");
}

/// A to-do the owner put away isn't listed, so it isn't opened by its id.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_to_do_put_away_is_not_opened_by_its_id() {
    let w = world();
    let (_, key) = w.connect("helper", "all", json!({})).await;
    let id = todo(&w.state, "Burn the old fern pots", "work");
    assert!(w.fetch(&key, &id).await.contains("old fern pots"));
    w.state
        .store
        .update_task(&owner(), &id, None, None, Some("archived"), None, None)
        .unwrap();
    let out = w.fetch(&key, &id).await;
    assert!(!out.contains("old fern pots"), "{out}");
}

/// WHY A JOB WAITS OR WAS REFUSED, for anyone but the owner, is one of
/// Hearthloom's fixed phrases: no budget, account, name or path.
#[tokio::test(flavor = "multi_thread")]
async fn test_only_the_owner_reads_a_reason_as_it_was_written() {
    let w = world();
    let (_, key) = w
        .connect("helper", "all", json!({"sees": {"agents": "status"}}))
        .await;
    let id = w.job_id("Repot the ferns");
    for (status, raw, phrase) in [
        (
            "queued",
            "waiting: Gardener has used its monthly budget ($12.50) and its charter pauses new \
             tasks there",
            "the budget the owner set",
        ),
        (
            "queued",
            "waiting: every Claude account is at its limit until 5 pm — the task starts then",
            "its AI account is at its limit",
        ),
        (
            "refused",
            "waiting: the procedure's approved commit can't be run: /srv/secret-repo",
            "the script the owner approved",
        ),
        (
            "refused",
            "your agent settings don't allow \"spend\" actions",
            "the owner's rules don't allow it",
        ),
        (
            "refused",
            "something new about /srv/secret-repo",
            "it never ran",
        ),
    ] {
        w.state
            .store
            .set_agent_task_status(&owner(), &id, status, None, Some(raw), None)
            .unwrap();
        let out = w.fetch(&key, &id).await;
        assert!(out.contains(phrase), "{raw}: {out}");
        for hidden in ["12.50", "5 pm", "robin", "spend"] {
            assert!(!out.contains(hidden), "{hidden}: {out}");
        }
        let mine = jobs::for_owner(&w.state, &json!({"id": id})).unwrap();
        let raw = raw.trim_start_matches("waiting: ");
        assert!(mine.contains(&raw[..20]) || status == "refused", "{mine}");
    }
}

/// A SHORT ANSWER SAYS IT IS SHORT: how many of how many, by the reader's own
/// limit — and which sources there was no time for.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_lookup_says_what_it_left_out() {
    let w = world();
    for i in 0..45 {
        todo(&w.state, &format!("Label fern pot {i}"), "work");
    }
    let hand = w.state.store.agents().unwrap()[0].clone();
    for i in 0..30 {
        job(&w.state, &hand, &format!("Prune fern {i}"), false);
    }
    let (_, key) = w.connect("helper", "all", json!({})).await;
    for (kind, query, args, says) in [
        ("tasks", "fern", json!({}), "the first 20 of 46."),
        ("tasks", "fern", json!({"limit": 50}), "the first 40 of 46."),
        ("agents", "", json!({}), "the first 20; there may be more."),
    ] {
        let mut args = args;
        args["in"] = json!(kind);
        args["query"] = json!(query);
        let out = w.tool(&key, "search", args).await;
        let note = out["structuredContent"]["note"].as_str().unwrap();
        assert!(note.contains(says), "{kind}: {note}");
        assert_eq!(note.matches("the first").count(), 1, "{note}");
    }
    let (_, shown) = w
        .ask(
            &key,
            &[
                json!({"calls": [{"tool": "tasks", "args": {"query": "fern"}}]}),
                json!({"answer": "Many.", "citations": []}),
            ],
        )
        .await;
    assert!(shown.contains("the first 40 of 46."), "{shown}");
}

/// EVERY SOURCE IS SEARCHED, and one there was no time for is named.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_origin_search_looks_in_every_source_or_names_it() {
    let w = world();
    for i in 0..8 {
        let folder = w._tmp.path().join(format!("shelf{i}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("moss{i}.txt")), "a moss leaflet").unwrap();
        w.state
            .store
            .register_virtual_source(
                &owner(),
                &format!("shelf{i}"),
                "hearthfs",
                &json!({"mount": folder.to_string_lossy(), "magic": false}),
                &["search".into(), "fetch".into()],
            )
            .unwrap();
    }
    let (_, key) = w.connect("helper", "all", json!({})).await;
    let out = w
        .tool(&key, "search", json!({"in": "origin", "query": "moss"}))
        .await
        .to_string();
    for i in 0..8 {
        assert!(out.contains(&format!("moss{i}.txt")), "shelf{i}: {out}");
    }
    let sources = w.state.store.list_virtual_sources().unwrap();
    let mut found = looks::Found::default();
    let none = std::time::Duration::ZERO;
    let wanted: Vec<_> = sources.iter().collect();
    looks::search_in_place(&w.state, &wanted, "moss", none, &mut found);
    for i in 0..8 {
        assert!(found.note.contains(&format!("shelf{i}")), "{}", found.note);
    }
    assert!(found.note.contains("Not searched"), "{}", found.note);
}

/// MEMORIES AND SWITCHES IN ONE SAVE: the key is judged by both, whichever
/// way round they change; leaving nothing on ends it.
#[tokio::test(flavor = "multi_thread")]
async fn test_memories_and_switches_are_saved_together() {
    let w = world();
    let (id, key) = w
        .connect(
            "helper",
            "compartments",
            json!({"compartments": ["area:work"]}),
        )
        .await;
    let save = |memory: &str, sees: Value| json!({"id": id, "clearance": {"memory": memory, "compartments": []}, "sees": sees});
    for body in [
        save("none", json!({"notes": "on"})),
        save("all", json!({"notes": "off"})),
    ] {
        let (status, out) = w.owner("POST", "/v1/agents/clearance", body).await;
        assert_eq!(status, StatusCode::OK, "{out}");
        assert!(!w.rpc(&key, "tools/list", json!({})).await.is_null());
    }
    let (status, _) = w
        .owner("POST", "/v1/agents/clearance", save("none", json!({})))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&w.app, "POST", "/mcp", json!({}), &key).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "nothing left on");
}

/// What an agent sees is set only while its host keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn test_what_an_agent_sees_waits_for_a_host_that_keeps_it() {
    let w = world();
    let remote = "ag_remotehand";
    w.state
        .store
        .agents_sync_apply(
            &json!({"directory": [{"agent_id": remote, "node_id": "nd_old",
            "node_name": "Old", "name": "Remote hand", "harness": "claude_code", "enabled": 1,
            "removed": 0, "updated_at": hearthloom_core::time::now_utc()}]}),
        )
        .unwrap();
    let publish = |roles: Value| {
        w.state
            .store
            .publish_node("nd_old", "Old", "laptop", &roles, "0.5.104")
            .unwrap()
    };
    publish(json!({"agent_charters": true, "agent_stop": true}));
    let no = json!({"id": remote, "sees": {"notes": "off"}});
    let (status, out) = w.owner("POST", "/v1/agents/sees", no.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    assert!(out.to_string().contains("too old to keep this"), "{out}");
    let both = json!({"id": remote, "clearance": {"memory": "none"}, "sees": {"notes": "off"}});
    let (status, _) = w.owner("POST", "/v1/agents/clearance", both).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    publish(json!({"agent_charters": true, "agent_stop": true, "agent_sees": true}));
    let (status, out) = w.owner("POST", "/v1/agents/sees", no).await;
    assert_eq!(status, StatusCode::OK, "{out}");
}

/// A to-do's note is a note: an agent reads it with the to-do only where it
/// sees notes, and only one it could open itself.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_to_dos_note_follows_what_an_agent_sees_of_notes() {
    let w = world();
    let with_note = |line: &str, note: &str, area: &str| {
        let id = todo(&w.state, line, "work");
        let (store, home) = (&w.state.store, &w.state.home);
        let note = store
            .create_note(&owner(), home, line, note, &[], area, None)
            .unwrap();
        let task = store.task(&id).unwrap().unwrap();
        assert!(store.first_task_note(&owner(), &task, &note).unwrap());
        id
    };
    let plain = with_note("Mend the fern shed", "The hinge is brass.", "work");
    let apart = with_note("Paint the fern shed", "Ask about the rash.", "health");
    let reach = |notes: &str| {
        json!({"compartments": ["area:work"],
               "sees": {"notes": notes, "tasks": "on", "agents": "off"}})
    };
    let (_, both) = w.connect("both", "compartments", reach("on")).await;
    let (_, tasks) = w.connect("tasks", "compartments", reach("off")).await;
    for (key, id, sees) in [
        (&both, &plain, true),
        (&both, &apart, false),
        (&tasks, &plain, false),
        (&tasks, &apart, false),
    ] {
        let one = w.tool(key, "fetch", json!({"id": id})).await.to_string();
        assert!(one.contains("the fern shed"), "{one}");
        assert_eq!(one.contains("hinge"), sees, "{one}");
        assert!(!one.contains("rash"), "{one}");
        let find = json!({"in": "tasks", "query": "shed"});
        let list = w.tool(key, "search", find).await.to_string();
        assert!(list.contains("Mend the fern shed"), "{list}");
        assert_eq!(list.contains("has a note"), key == &both, "{list}");
        assert!(!list.contains("hinge") && !list.contains("rash"), "{list}");
    }
}
