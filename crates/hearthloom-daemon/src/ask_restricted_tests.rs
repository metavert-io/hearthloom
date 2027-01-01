//! Ask for a key limited by compartments or bound to an agent: RESTRICTED
//! MODE (rlm.rs `AskReach::Restricted`), end to end through the router —
//! what the model is shown, which handles run, whose conversation it may
//! carry on — and the owner's and an unlimited key's Ask, unchanged.

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use hearthloom_core::ingest::{EpisodeDraft, IngestBatch};
use hearthloom_core::provider::{Completion, LlmProvider, Stop, Tier, Usage};
use hearthloom_core::store::{Access, Actor, AgentIn, Clearance, KeyGrants, ReadScope};
use hearthloom_core::time::{EventTime, TimeUncertainty};
use hearthloom_core::{Home, Store};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::agents::clearance::{KeyAccess, KeyReads};
use crate::rlm::{AskLimits, AskReach, RESTRICTED_SYSTEM_PROMPT};
use crate::AppState;

/// A provider that answers from a script and keeps every (system, prompt)
/// it was sent.
#[derive(Default)]
pub(crate) struct Script {
    replies: Mutex<std::collections::VecDeque<String>>,
    seen: Mutex<Vec<(String, String)>>,
}

impl Script {
    pub(crate) fn queue(&self, replies: &[Value]) {
        let mut queued = self.replies.lock().unwrap();
        queued.clear();
        queued.extend(replies.iter().map(|r| r.to_string()));
    }
    pub(crate) fn seen_since(&self, from: usize) -> Vec<(String, String)> {
        self.seen.lock().unwrap()[from..].to_vec()
    }
    pub(crate) fn seen_len(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

#[async_trait::async_trait]
impl LlmProvider for Script {
    fn name(&self) -> &str {
        "scripted"
    }
    fn available(&self) -> bool {
        true
    }
    async fn complete(
        &self,
        _tier: Tier,
        system: &str,
        prompt: &str,
        _max: u32,
    ) -> anyhow::Result<Completion> {
        self.seen
            .lock()
            .unwrap()
            .push((system.to_string(), prompt.to_string()));
        let text = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| json!({"answer": "done", "citations": []}).to_string());
        Ok(Completion {
            text,
            model: "scripted-1".into(),
            usage: Some(Usage {
                input_tokens: 10,
                output_tokens: 5,
                ..Default::default()
            }),
            stop: Stop::End,
        })
    }
    fn model_for(&self, _tier: Tier) -> &str {
        "scripted-1"
    }
    async fn validate_model(&self, _model: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Invented words, one memory per life area (and one in the vault), all
/// about the same thing so one search finds them all.
const WORK_TEXT: &str = "quayside ledger: the berth contract renews in march";
const PERSONAL_TEXT: &str = "quayside ledger: my sister borrowed the kayak";
const VAULT_TEXT: &str = "quayside ledger: the clinic results came back";
const BRAIN_MARK: &str = "LANTERN-OWL self-model line";

fn draft(source_ref: &str, body: &str, scope: &str) -> EpisodeDraft {
    EpisodeDraft {
        source: "fieldnotes".into(),
        source_ref: source_ref.into(),
        kind: "note".into(),
        title: format!("quayside {source_ref}"),
        body: body.into(),
        event_time: EventTime::parse_rfc3339("2026-11-02T10:00:00Z", TimeUncertainty::Exact)
            .unwrap(),
        trust: "self".into(),
        scope: Some(scope.into()),
        entities: vec![],
        edges: vec![],
    }
}

struct World {
    state: AppState,
    script: Arc<Script>,
    work: String,
    personal: String,
    vaulted: String,
    _tmp: tempfile::TempDir,
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let home = Home::at(tmp.path());
    home.init().unwrap();
    let store = Store::open(&home.db_path()).unwrap();
    store
        .apply_batch(
            &home,
            &IngestBatch {
                actor: "adapter:test".into(),
                session_id: None,
                episodes: vec![
                    draft("w1", WORK_TEXT, "work"),
                    draft("p1", PERSONAL_TEXT, "personal"),
                    draft("v1", VAULT_TEXT, "private"),
                ],
            },
        )
        .unwrap();
    std::fs::write(
        home.brain_index_path(),
        format!("# BRAIN\n\n## Self-model\n{BRAIN_MARK}\n"),
    )
    .unwrap();
    let script = Arc::new(Script::default());
    let state = AppState {
        store: Arc::new(store),
        home,
        embedder: None,
        llm: Some(script.clone()),
        auth_locked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        bus: Default::default(),
        killswitch: Default::default(),
        running: Default::default(),
    };
    let id = |r: &str| hearthloom_core::ids::episode_id("fieldnotes", r);
    World {
        state,
        script,
        work: id("w1"),
        personal: id("p1"),
        vaulted: id("v1"),
        _tmp: tmp,
    }
}

fn owner() -> Actor {
    Actor::new("human:dashboard")
}

/// An agent cleared for `area:work` only, and its key (Ask granted).
fn work_agent(state: &AppState) -> (String, String) {
    let agent = state
        .store
        .save_agent(
            &owner(),
            None,
            &AgentIn {
                name: "Quill".into(),
                harness: "claude_code".into(),
                config: json!({}),
                enabled: Some(true),
            },
        )
        .unwrap();
    let clearance =
        Clearance::check(&json!({"memory": "compartments", "compartments": ["area:work"]}))
            .unwrap();
    crate::agents::clearance::set_clearance(state, &agent.id, &clearance, &owner()).unwrap();
    let grants = KeyGrants {
        memory: Access::Read,
        ask: true,
        agent: Some(agent.id.clone()),
        ..Default::default()
    };
    grants
        .validate()
        .expect("Ask goes with an agent binding now");
    let (row, secret) = state
        .store
        .create_api_key_scoped(&owner(), "agent:Quill", &[], None, Some(&grants))
        .unwrap();
    state
        .store
        .set_agent_credentials(&agent.id, Some(&row.id), None)
        .unwrap();
    (agent.id, secret)
}

fn key(state: &AppState, name: &str, grants: KeyGrants) -> String {
    grants.validate().unwrap();
    state
        .store
        .create_api_key_scoped(&owner(), name, &[], None, Some(&grants))
        .unwrap()
        .1
}

async fn ask(state: &AppState, secret: &str, body: Value) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/query")
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let res = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes)})),
    )
}

/// What a restricted ask tries, round by round: every handle it has, the
/// memories outside its compartments and in the vault by id, and every
/// handle it doesn't have.
fn probing_script(w: &World) -> Vec<Value> {
    vec![
        json!({"calls": [
            {"tool": "search", "args": {"query": "quayside ledger"}},
            {"tool": "read_episode", "args": {"id": w.personal}},
            {"tool": "read_episode", "args": {"id": w.vaulted}},
            {"tool": "recall", "args": {"date": "2026-11-02"}},
        ]}),
        json!({"calls": [
            {"tool": "sql", "args": {"query": "SELECT title FROM episodes WHERE superseded_by IS NULL"}},
            {"tool": "map", "args": {"sql": "SELECT id, title FROM episodes WHERE superseded_by IS NULL", "instruction": "x"}},
            {"tool": "vfetch", "args": {"source": "papers", "path": "a.txt"}},
            {"tool": "llm_usage", "args": {}},
        ]}),
        json!({"calls": [
            {"tool": "agents", "args": {}},
            {"tool": "recipes", "args": {}},
            {"tool": "nsearch", "args": {"friend": "ann", "query": "x"}},
            {"tool": "traverse", "args": {"start": "quayside"}},
        ]}),
        json!({"answer": "The berth contract renews in March.", "citations": [w.work, w.personal]}),
    ]
}

/// RESTRICTED MODE SHOWS THE MODEL ONLY WHAT THE KEY MAY READ: a fixed
/// prompt with no BRAIN.md and no inventory, the pre-search and every
/// handle under the key's compartments, nothing from the vault, and no
/// handle that reads outside the filter offered or run — for an agent's key
/// and for an area-limited key alike. Its asker is the one the server names.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_restricted_ask_shows_the_model_only_what_the_key_may_read() {
    let w = world();
    let (agent_id, agent_key) = work_agent(&w.state);
    let area_key = key(
        &w.state,
        "work-reader",
        KeyGrants {
            memory: Access::Read,
            ask: true,
            areas: Some(vec!["work".into()]),
            ..Default::default()
        },
    );
    // another key's asks are its own by its id (`http::asker_of`)
    let area_key_id = w.state.store.verify_api_key(&area_key).unwrap().unwrap().id;
    for (secret, asker) in [
        (agent_key, format!("agent:{agent_id}")),
        (area_key, format!("agent:key:work-reader#{area_key_id}")),
    ] {
        w.script.queue(&probing_script(&w));
        let from = w.script.seen_len();
        let (status, body) = ask(
            &w.state,
            &secret,
            json!({"question": "what does the quayside ledger say?", "actor": "human:dashboard"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["restricted"], true, "{body}");
        let seen = w.script.seen_since(from);
        assert!(!seen.is_empty());
        for (system, prompt) in &seen {
            assert_eq!(
                system, &seen[0].0,
                "byte-stable: nothing in it changes between rounds"
            );
            assert!(system.starts_with(RESTRICTED_SYSTEM_PROMPT));
            assert!(
                system.contains("can't see") && system.contains("agents and their jobs"),
                "says what it can't see: {system}"
            );
            assert!(!system.contains(BRAIN_MARK) && !system.contains("Episode inventory"));
            assert!(!prompt.contains("kayak"), "another compartment: {prompt}");
            assert!(!prompt.contains("clinic"), "the vault: {prompt}");
            assert!(!prompt.contains(BRAIN_MARK));
        }
        let last = &seen.last().unwrap().1;
        assert!(
            last.contains("berth contract"),
            "its own compartment: {last}"
        );
        assert!(
            last.contains("[pre-search]"),
            "the pre-search ran, filtered"
        );
        // the handles it doesn't have were refused and never ran
        let steps = body["transcript"].as_array().unwrap();
        let ran: Vec<&str> = steps
            .iter()
            .filter(|s| s["kind"] == "tool" || s["kind"] == "seed")
            .filter_map(|s| s["tool"].as_str())
            .collect();
        for tool in ran.iter() {
            assert!(
                crate::rlm::RESTRICTED_HANDLES.contains(tool),
                "{tool} ran in restricted mode"
            );
        }
        let refused: Vec<&str> = steps
            .iter()
            .filter(|s| s["kind"] == "refused")
            .filter_map(|s| s["tool"].as_str())
            .collect();
        for tool in [
            "sql",
            "map",
            "vfetch",
            "llm_usage",
            "agents",
            "recipes",
            "nsearch",
        ] {
            assert!(refused.contains(&tool), "{tool} not refused: {refused:?}");
        }
        assert!(last.contains("that tool isn't available to this asker"));
        // a memory it can't read never counts as evidence
        let citations: Vec<&str> = body["citations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(citations, [w.work.as_str()], "{body}");
        let ask_id = body["ask_id"].as_str().unwrap();
        assert_eq!(
            w.state.store.ask_asked_by(ask_id).unwrap().as_deref(),
            Some(asker.as_str()),
            "named by the server, never the claimed actor"
        );
        assert!(body["task"].is_null());
    }
}

/// A restricted asker carries on only a conversation it asked every turn
/// of: not the owner's, not another key's — its own, yes.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_thread_is_carried_on_only_by_its_own_asker() {
    let w = world();
    let (_, agent_key) = work_agent(&w.state);
    let other = key(
        &w.state,
        "other-reader",
        KeyGrants {
            memory: Access::Read,
            ask: true,
            areas: Some(vec!["work".into()]),
            ..Default::default()
        },
    );
    let (_, admin) = w
        .state
        .store
        .create_api_key(&owner(), "cli", &["admin".into()], None)
        .unwrap();
    let answer = json!({"answer": "Noted.", "citations": []});
    // the owner's conversation (the full Ask: BRAIN.md is in its prompt)
    w.script.queue(std::slice::from_ref(&answer));
    let from = w.script.seen_len();
    let (status, owners) = ask(
        &w.state,
        &admin,
        json!({"question": "tell me about the kayak"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{owners}");
    assert_eq!(owners["restricted"], false);
    assert!(w.script.seen_since(from)[0].0.contains(BRAIN_MARK));
    let owners_id = owners["ask_id"].as_str().unwrap().to_string();
    let (status, refused) = ask(
        &w.state,
        &agent_key,
        json!({"question": "and what else?", "thread": [owners_id]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    // its own conversation it may carry on; another key may not
    w.script.queue(std::slice::from_ref(&answer));
    let (status, first) = ask(
        &w.state,
        &agent_key,
        json!({"question": "what renews in march?"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_id = first["ask_id"].as_str().unwrap().to_string();
    w.script.queue(std::slice::from_ref(&answer));
    let (status, second) = ask(
        &w.state,
        &agent_key,
        json!({"question": "and when exactly?", "thread": [first_id.clone()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["thread"], first_id.as_str());
    let (status, theirs) = ask(
        &w.state,
        &other,
        json!({"question": "and who signed it?", "thread": [first_id]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{theirs}");
}

/// An unlimited key with the Ask grant keeps the owner's handle set and
/// prompt (no regression): its `sql` runs.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_unlimited_ask_key_keeps_every_handle() {
    let w = world();
    let helper = key(
        &w.state,
        "helper",
        KeyGrants {
            ask: true,
            ..Default::default()
        },
    );
    w.script.queue(&[
        json!({"tool": "sql", "args": {"query": "SELECT COUNT(*) FROM episodes WHERE superseded_by IS NULL"}}),
        json!({"answer": "Some.", "citations": []}),
    ]);
    let from = w.script.seen_len();
    let (status, body) = ask(&w.state, &helper, json!({"question": "how many?"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restricted"], false);
    let seen = w.script.seen_since(from);
    assert!(seen[0].0.contains("Episode inventory") && seen[0].0.contains("- sql {query}"));
    let step = body["transcript"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["tool"] == "sql")
        .unwrap()
        .clone();
    assert_eq!(step["kind"], "tool");
    assert_eq!(step["failed"], false, "{step}");
}

/// The full Ask never runs under a compartment filter, whatever its caller
/// passed: it fails closed.
#[tokio::test(flavor = "multi_thread")]
async fn test_the_full_ask_refuses_to_run_under_a_compartment_filter() {
    let w = world();
    let filter = w
        .state
        .store
        .compartment_filter(&["area:work".into()])
        .unwrap();
    let scope = ReadScope::with_compartments("key:x", Some(filter));
    let state = w.state.clone();
    let result = crate::scoped::Scoped::new(scope, async move {
        crate::rlm::run_query_with(
            &state,
            "ask_x",
            "what does the ledger say?",
            &Actor::new("agent:key:x"),
            &[],
            None,
            &AskReach::Full,
            AskLimits::default(),
            &Default::default(),
        )
        .await
    })
    .await;
    assert!(result.is_err());
}

/// THE BACKSTOP: what a read path's guard let through but the access
/// refuses is dropped — an agent's key, or any limited key.
#[test]
fn test_the_backstop_refuses_what_the_access_does_not_admit() {
    let w = world();
    let filter = w
        .state
        .store
        .compartment_filter(&["area:work".into()])
        .unwrap();
    for agent in [None, Some("ag_quill".to_string())] {
        let access = KeyAccess {
            agent,
            reads: KeyReads::Within(filter.clone()),
            live: Default::default(),
        };
        let refused = crate::agents::clearance::refused_reads(
            &w.state,
            &access,
            &[w.work.clone(), w.personal.clone(), w.vaulted.clone()],
            &[],
        )
        .unwrap();
        assert!(!refused.contains(&w.work));
        assert!(refused.contains(&w.personal) && refused.contains(&w.vaulted));
    }
    let refused = KeyAccess {
        agent: None,
        reads: KeyReads::Refused("no".into()),
        live: Default::default(),
    };
    assert!(crate::agents::clearance::refused_reads(
        &w.state,
        &refused,
        std::slice::from_ref(&w.work),
        &[]
    )
    .is_err());
}

/// A REPLAY CHECKS WHAT EACH LOOKUP RECORDED IT RETURNED, BY ID: a turn
/// is replayed only when every memory and entity its lookups returned is
/// still readable — an id the record doesn't hold (any more) included —
/// and a lookup that ran without recording what it returned (graph names
/// an unrestricted turn showed, a step this build didn't write) can't be
/// checked. A lookup that failed returned nothing.
#[test]
fn test_a_replay_checks_what_each_lookup_returned_by_id() {
    let w = world();
    let filter = w
        .state
        .store
        .compartment_filter(&["area:work".into()])
        .unwrap();
    let access = KeyAccess {
        agent: Some("ag_quill".into()),
        reads: KeyReads::Within(filter),
        live: Default::default(),
    };
    let step = |shown: Value| json!({"kind": "tool", "tool": "search", "failed": false, "result_full": "", "shown": shown});
    let readable = |transcript: Value| {
        crate::agents::clearance::turn_still_readable(&w.state, &access, &transcript)
    };
    assert!(readable(json!([])), "a turn that read nothing");
    assert!(readable(json!([step(
        json!({"episodes": [w.work], "entities": []})
    )])));
    assert!(!readable(json!([step(
        json!({"episodes": [w.personal], "entities": []})
    )])));
    assert!(!readable(json!([step(
        json!({"episodes": [w.vaulted], "entities": []})
    )])));
    assert!(
        !readable(json!([step(
            json!({"episodes": ["ep_never_held"], "entities": []})
        )])),
        "an id the record doesn't hold"
    );
    assert!(
        !readable(json!([step(
            json!({"episodes": [], "entities": ["en_never_held"]})
        )])),
        "an entity the record doesn't hold"
    );
    // a lookup that recorded nothing — graph names, an unrestricted turn
    assert!(!readable(json!([
        {"kind": "tool", "tool": "traverse", "failed": false, "result_full": "1 hops\nA —knows→ B"}
    ])));
    assert!(!readable(json!([
        {"kind": "seed", "tool": "search", "result_full": format!("{} | x", w.work)}
    ])));
    // a failed lookup returned nothing; a refused one never ran
    assert!(readable(json!([
        {"kind": "tool", "tool": "read_episode", "failed": true, "result_full": "TOOL ERROR: no"},
        {"kind": "refused", "tool": "sql"},
    ])));
}

/// A TURN DRAWS ON THE ANSWERS BEFORE IT: once a clearance narrows past
/// what an earlier turn read, that turn's answer is withheld from the
/// conversation — and so is every later one, which read nothing itself
/// but could repeat it — while the turns before it still replay.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_narrowed_clearance_withholds_every_answer_from_that_turn_on() {
    let w = world();
    let (agent_id, agent_key) = work_agent(&w.state);
    // turn one reads nothing: its answer replays whatever comes after
    w.script
        .queue(&[json!({"answer": "ANSWER-ZERO nothing yet", "citations": []})]);
    let (status, zero) = ask(&w.state, &agent_key, json!({"question": "hello?"})).await;
    assert_eq!(status, StatusCode::OK, "{zero}");
    let thread = zero["ask_id"].as_str().unwrap().to_string();
    // turn two reads the work memory
    w.script.queue(&[
        json!({"calls": [{"tool": "read_episode", "args": {"id": w.work}}]}),
        json!({"answer": "ANSWER-ONE the berth renews in march", "citations": [w.work]}),
    ]);
    let (status, one) = ask(
        &w.state,
        &agent_key,
        json!({"question": "and?", "thread": [thread.clone()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    // turn three answers from turn two's answer alone
    w.script
        .queue(&[json!({"answer": "ANSWER-TWO in march, as I said", "citations": []})]);
    let (status, two) = ask(
        &w.state,
        &agent_key,
        json!({"question": "when?", "thread": [thread.clone()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{two}");
    // the owner narrows the agent to its personal area
    let personal =
        Clearance::check(&json!({"memory": "compartments", "compartments": ["area:personal"]}))
            .unwrap();
    crate::agents::clearance::set_clearance(&w.state, &agent_id, &personal, &owner()).unwrap();
    // whatever turns the request names, and in whatever order
    let turns = w.state.store.ask_thread(&thread).unwrap();
    let mut ids: Vec<String> = turns.iter().map(|t| t.id.clone()).collect();
    ids.reverse();
    for named in [ids.clone(), ids[..2].to_vec()] {
        w.script
            .queue(&[json!({"answer": "done", "citations": []})]);
        let from = w.script.seen_len();
        let (status, next) = ask(
            &w.state,
            &agent_key,
            json!({"question": "go on?", "thread": named}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{next}");
        let prompt = &w.script.seen_since(from)[0].1;
        assert!(!prompt.contains("ANSWER-ONE"), "{prompt}");
        assert!(!prompt.contains("ANSWER-TWO"), "{prompt}");
        assert!(prompt.contains("not shown"), "{prompt}");
    }
    let from = w.script.seen_len();
    w.script
        .queue(&[json!({"answer": "done", "citations": []})]);
    let (status, _) = ask(
        &w.state,
        &agent_key,
        json!({"question": "go on?", "thread": [thread]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(w.script.seen_since(from)[0].1.contains("ANSWER-ZERO"));
}

/// TWO KEYS CAN SHARE A NAME, NEVER A CONVERSATION: a key's asks are its
/// own by its id.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_key_of_the_same_name_carries_on_nothing() {
    let w = world();
    let grants = || KeyGrants {
        memory: Access::Read,
        ask: true,
        areas: Some(vec!["work".into()]),
        ..Default::default()
    };
    let first = key(&w.state, "twin", grants());
    let second = key(&w.state, "twin", grants());
    w.script
        .queue(&[json!({"answer": "Noted.", "citations": []})]);
    let (status, asked) = ask(&w.state, &first, json!({"question": "hello?"})).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    let thread = asked["ask_id"].as_str().unwrap().to_string();
    let (status, theirs) = ask(
        &w.state,
        &second,
        json!({"question": "and?", "thread": [thread.clone()]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{theirs}");
    w.script
        .queue(&[json!({"answer": "Noted.", "citations": []})]);
    let (status, own) = ask(
        &w.state,
        &first,
        json!({"question": "and?", "thread": [thread]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{own}");
}

/* ————— the MCP `ask` tool ————— */

/// One JSON-RPC call to /mcp through the whole router.
async fn rpc(state: &AppState, secret: &str, method: &str, params: Value) -> Value {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        ))
        .unwrap();
    let res = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn listed(reply: &Value) -> Vec<String> {
    reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect()
}

/// `ask` is listed only for a key whose grants include Ask, on a node that
/// can answer, and `tools/call` agrees; it reads only, and answers with
/// the memories it cites, by id and title, and the thread to carry on.
#[tokio::test(flavor = "multi_thread")]
async fn test_the_mcp_ask_tool_is_only_for_keys_that_may_ask() {
    let mut w = world();
    let (_, agent_key) = work_agent(&w.state);
    let reader = key(
        &w.state,
        "reader",
        KeyGrants {
            memory: Access::Read,
            ..Default::default()
        },
    );
    // without the grant: not listed, and unknown when called
    let reply = rpc(&w.state, &reader, "tools/list", json!({})).await;
    assert!(!listed(&reply).contains(&"ask".to_string()), "{reply}");
    let reply = rpc(
        &w.state,
        &reader,
        "tools/call",
        json!({"name": "ask", "arguments": {"question": "what renews?"}}),
    )
    .await;
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown tool")),
        "{reply}"
    );
    // with it: listed, read-only, and it answers restricted
    let reply = rpc(&w.state, &agent_key, "tools/list", json!({})).await;
    let tool = reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ask")
        .cloned()
        .unwrap_or_else(|| panic!("{reply}"));
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    w.script.queue(&[
        json!({"tool": "sql", "args": {"query": "SELECT 1"}}),
        json!({"answer": "It renews in March.", "citations": [w.work, w.personal]}),
    ]);
    let from = w.script.seen_len();
    let reply = rpc(
        &w.state,
        &agent_key,
        "tools/call",
        json!({"name": "ask", "arguments": {"question": "what renews in march?"}}),
    )
    .await;
    let result = &reply["result"];
    assert_eq!(result["isError"], false, "{reply}");
    let structured = &result["structuredContent"];
    assert!(
        structured["answer"]
            .as_str()
            .unwrap()
            .starts_with("It renews in March."),
        "{structured}"
    );
    assert_eq!(
        structured["citations"],
        json!([{"id": w.work, "title": "quayside w1"}]),
        "only what it may read is cited"
    );
    let thread = structured["thread"].as_str().unwrap().to_string();
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&thread));
    assert!(w
        .script
        .seen_since(from)
        .iter()
        .all(|(system, _)| system.starts_with(RESTRICTED_SYSTEM_PROMPT)));
    // a follow-up in its own thread
    w.script
        .queue(&[json!({"answer": "On the first.", "citations": []})]);
    let reply = rpc(
        &w.state,
        &agent_key,
        "tools/call",
        json!({"name": "ask", "arguments": {"question": "which day?", "thread": thread}}),
    )
    .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["thread"],
        thread.as_str()
    );
    // a node with no AI provider lists no `ask`, and says why when called
    w.state.llm = None;
    let reply = rpc(&w.state, &agent_key, "tools/list", json!({})).await;
    assert!(!listed(&reply).contains(&"ask".to_string()));
    let reply = rpc(
        &w.state,
        &agent_key,
        "tools/call",
        json!({"name": "ask", "arguments": {"question": "what renews?"}}),
    )
    .await;
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert!(reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("no AI provider"));
}

/// A provider that takes its time over every reply.
struct Slow;

#[async_trait::async_trait]
impl LlmProvider for Slow {
    fn name(&self) -> &str {
        "slow"
    }
    fn available(&self) -> bool {
        true
    }
    async fn complete(&self, _: Tier, _: &str, _: &str, _: u32) -> anyhow::Result<Completion> {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        Ok(Completion {
            text: json!({"tool": "search", "args": {"query": "quayside"}}).to_string(),
            model: "slow-1".into(),
            usage: None,
            stop: Stop::End,
        })
    }
    fn model_for(&self, _tier: Tier) -> &str {
        "slow-1"
    }
    async fn validate_model(&self, _model: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// An ask held to a deadline stops in time and says so, never running on
/// past it (an MCP client would drop it, answer and all); MCP's limits are
/// under a minute and fewer rounds than the panel's.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_ask_with_a_deadline_stops_in_time() {
    let mcp = AskLimits::mcp();
    assert!(mcp.deadline.unwrap() < std::time::Duration::from_secs(60));
    // most of it for lookups, the end of it for the answer
    assert!(mcp.answer_reserve * 2 < mcp.deadline.unwrap());
    assert!(!mcp.answer_reserve.is_zero());
    assert!(mcp.rounds < AskLimits::default().rounds);
    let mut w = world();
    w.state.llm = Some(Arc::new(Slow));
    let started = std::time::Instant::now();
    let outcome = crate::rlm::run_query_with(
        &w.state,
        "ask_slow",
        "what does the ledger say?",
        &owner(),
        &[],
        None,
        &AskReach::Full,
        AskLimits {
            rounds: 3,
            deadline: Some(std::time::Duration::from_millis(300)),
            answer_reserve: std::time::Duration::ZERO,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    assert!(outcome.incomplete);
    assert!(
        outcome.answer.contains("ran out of time"),
        "{}",
        outcome.answer
    );
}
