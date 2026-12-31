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
    report(&state, &done, true, REPORT).unwrap();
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
