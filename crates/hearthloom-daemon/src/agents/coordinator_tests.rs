//! Ask as coordinator, end to end through the daemon: the roster handles
//! (`agents`, `agent`, `board`) show only what the asker may see; reading an
//! agent's words through them taints the ask, so its hand-off asks the
//! owner; Ask never offers a stopped agent or one it may not use, and a
//! hand-off to one is refused; a plan Ask drafts is posted only by the
//! owner's own confirmation; and Ask's system prompt doesn't move between
//! asks while the agents don't.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use hearthloom_core::provider::{Completion, LlmProvider, Stop, Tier, Usage};
use hearthloom_core::store::{Actor, AgentRow, Clearance, KeyGrants, NewBoardEntry, ReadScope};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::super::order_tests::{auto, clear_for_all, new_agent, owner, state};
use crate::AppState;

/// A provider that replays scripted replies and records every system
/// prompt it was sent.
#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<String>>,
    systems: Mutex<Vec<String>>,
}

impl Script {
    fn queue(&self, replies: &[Value]) {
        self.replies
            .lock()
            .unwrap()
            .extend(replies.iter().map(Value::to_string));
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
        _prompt: &str,
        _max: u32,
    ) -> anyhow::Result<Completion> {
        self.systems.lock().unwrap().push(system.to_string());
        let text = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("the script ran out");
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

/// A node with a scripted model.
fn scripted() -> (AppState, Arc<Script>, tempfile::TempDir) {
    let (mut state, tmp) = state();
    let script = Arc::new(Script::default());
    state.llm = Some(script.clone());
    (state, script, tmp)
}

/// An admin key — the owner's own hand — as (its id, its secret).
fn admin(state: &AppState, name: &str) -> (String, String) {
    let (row, secret) = state
        .store
        .create_api_key_scoped(&owner(), name, &["admin".into()], None, None)
        .unwrap();
    (row.id, secret)
}

/// Open the vault for the viewer that key reads as.
fn unlock(state: &AppState, key_id: &str) {
    let _me = hearthloom_core::store::enter_viewer(&format!("key:{key_id}"));
    state.store.vault_unlock(5);
}

/// Set an agent's role and strengths, and whether Ask may use it.
fn charter(state: &AppState, agent: &AgentRow, role: &str, strengths: &[&str], ask: bool) {
    let c = state
        .store
        .agent_charter(&agent.id)
        .unwrap()
        .merged(&json!({"role": role, "strengths": strengths, "ask_may_use": ask}))
        .unwrap();
    state
        .store
        .agent_charter_set(&owner(), &agent.id, &c)
        .unwrap();
}

/// A run of the agent that finished with a report; the task's id.
fn finished_run(state: &AppState, agent: &AgentRow, request: &str, sensitive: bool) -> String {
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            request,
            "b",
            &[],
            None,
            sensitive,
        )
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    super::super::report(state, &task.id, true, "three lines").unwrap();
    task.id
}

/// One of the owner's memories, in `area`; its id.
fn remember(state: &AppState, r: &str, area: &str, title: &str) -> String {
    state
        .store
        .apply_batch(
            &state.home,
            &hearthloom_core::IngestBatch {
                actor: "human:dashboard".into(),
                session_id: None,
                episodes: vec![hearthloom_core::EpisodeDraft {
                    source: "notes".into(),
                    source_ref: r.into(),
                    kind: "note".into(),
                    title: title.into(),
                    body: format!("{title} — written down"),
                    event_time: hearthloom_core::EventTime::parse_rfc3339(
                        "2026-05-01T09:00:00Z",
                        hearthloom_core::TimeUncertainty::Exact,
                    )
                    .unwrap(),
                    trust: "self".into(),
                    scope: Some(area.into()),
                    entities: vec![],
                    edges: vec![],
                }],
            },
        )
        .unwrap();
    hearthloom_core::ids::episode_id("notes", r)
}

/// An entry an agent wrote on a board, carrying `labels` beside its own.
fn agent_entry(
    state: &AppState,
    agent: &AgentRow,
    board: &hearthloom_core::store::BoardRow,
    text: &str,
    mut labels: Vec<hearthloom_core::store::ContentLabel>,
) -> String {
    labels.push(hearthloom_core::store::ContentLabel::agent_wrote(
        &agent.id,
        &agent.name,
        &Clearance::all(),
    ));
    state
        .store
        .board_entry_add(
            &Actor::new(format!("agent:{}", agent.name)),
            &state.home,
            &NewBoardEntry {
                board_id: board.id.clone(),
                writer: format!("agent:{}", agent.id),
                writer_name: agent.name.clone(),
                kind: "entry".into(),
                body: text.into(),
                labels,
                status: "live".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id
}

fn board(
    state: &AppState,
    name: &str,
    compartment: &str,
    scope: &str,
) -> hearthloom_core::store::BoardRow {
    state
        .store
        .create_board(&owner(), &state.home, name, "", "", compartment, scope)
        .unwrap()
}

fn tool(state: &AppState, tool: &str, args: Value) -> anyhow::Result<String> {
    crate::rlm::run_tool_for_test(state, tool, &args)
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Value,
    secret: &str,
) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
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

/// Ask a question through the router with a key, the model replying as
/// scripted; the response.
async fn ask(
    state: &AppState,
    script: &Script,
    secret: &str,
    question: &str,
    replies: &[Value],
) -> Value {
    script.queue(replies);
    let app = crate::http::router(state.clone());
    let (status, body) = call(
        &app,
        "POST",
        "/v1/query",
        json!({"question": question}),
        secret,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        script.replies.lock().unwrap().is_empty(),
        "every scripted reply was asked for: {body}"
    );
    body
}

/// The result an ask's step with this tool got, from its trace.
fn step_result(response: &Value, tool: &str) -> (String, bool) {
    let step = response["transcript"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["tool"] == tool)
        .unwrap_or_else(|| panic!("no {tool} step: {response}"));
    (
        step["result_full"].as_str().unwrap_or("").to_string(),
        step["failed"] == true,
    )
}

fn answer(text: &str) -> Value {
    json!({"answer": text, "citations": []})
}

fn delegate(to: &str, needs: &[&str]) -> Value {
    json!({"delegate": {"task": "Look over the release notes and say what is missing.",
                        "needs": needs, "agent": to},
           "answer": "Handing it on.", "citations": []})
}

/// THE ROSTER HANDLES SHOW ONLY WHAT THE ASKER MAY SEE: with the vault
/// locked, no private report, no vaulted board, no entry carrying what the
/// vault now holds, no clearance, and no charter of an agent Ask may not use
/// — never a count of what was left out; with the asker's own vault open,
/// all of it. The vault is per viewer: another of the owner's keys reads
/// locked while one is open. A key that isn't the owner's sees none of it.
#[tokio::test(flavor = "multi_thread")]
async fn test_the_roster_handles_show_only_what_the_asker_may_see() {
    let (state, script, _tmp) = scripted();
    let research = new_agent(&state, "research-agent", json!({}));
    charter(&state, &research, "Release research", &["changelogs"], true);
    let archive = new_agent(&state, "archive-agent", json!({}));
    charter(
        &state,
        &archive,
        "Keeps the sealed archive",
        &["filing"],
        false,
    );
    finished_run(&state, &research, "tidy the release notes", false);
    finished_run(&state, &research, "look over the vaulted plan", true);
    let release = board(&state, "release-board", "area:work", "work");
    super::super::coordination::owner_board_write(&state, &release, None, "ship on Friday")
        .unwrap();
    let figures = remember(&state, "launch-figures", "work", "the launch figures");
    let labels = state
        .store
        .episode_labels(std::slice::from_ref(&figures))
        .unwrap();
    agent_entry(
        &state,
        &research,
        &release,
        "the launch figures are in",
        labels,
    );
    state
        .store
        .set_episode_scopes(&owner(), std::slice::from_ref(&figures), "private")
        .unwrap();
    board(&state, "sealed-board", "source:notes", "private");

    // locked
    let agents = tool(&state, "agents", json!({})).unwrap();
    assert!(
        agents.contains("research-agent") && agents.contains("Ask may use: yes"),
        "{agents}"
    );
    assert!(agents.contains("tidy the release notes"), "{agents}");
    assert!(
        agents.contains("Release research"),
        "an agent Ask may use: its prompt has it"
    );
    assert!(
        agents.contains("archive-agent") && agents.contains("Ask may use: no"),
        "{agents}"
    );
    for hidden in ["vaulted plan", "sealed archive"] {
        assert!(
            !agents.contains(hidden),
            "{hidden} shows while locked: {agents}"
        );
    }
    let described = tool(&state, "agent", json!({"name": "research-agent"})).unwrap();
    assert!(!described.contains("clearance:"), "{described}");
    assert!(
        described.contains("shows only with the vault open"),
        "{described}"
    );
    assert!(!described.contains("vaulted plan"), "{described}");
    let boards = tool(&state, "board", json!({})).unwrap();
    assert!(
        boards.contains("release-board") && !boards.contains("sealed-board"),
        "{boards}"
    );
    let read = tool(&state, "board", json!({"name": "release-board"})).unwrap();
    assert!(
        read.contains("ship on Friday") && read.contains("withheld"),
        "{read}"
    );
    assert!(!read.contains("launch figures are in"), "{read}");
    let sealed = tool(&state, "board", json!({"name": "sealed-board"})).unwrap_err();
    assert!(sealed.to_string().contains("no board named"), "{sealed}");

    // the asker's own vault open
    let (a_id, a_secret) = admin(&state, "cli");
    let (_, b_secret) = admin(&state, "phone");
    unlock(&state, &a_id);
    {
        let _me = hearthloom_core::store::enter_viewer(&format!("key:{a_id}"));
        let agents = tool(&state, "agents", json!({})).unwrap();
        assert!(agents.contains("sealed archive"), "{agents}");
        let described = tool(&state, "agent", json!({"name": "research-agent"})).unwrap();
        assert!(described.contains("clearance: memory none"), "{described}");
        assert!(described.contains("vaulted plan"), "{described}");
        assert!(described.contains("tidy the release notes"), "{described}");
        let read = tool(&state, "board", json!({"name": "release-board"})).unwrap();
        assert!(
            read.contains("launch figures are in") && !read.contains("withheld"),
            "{read}"
        );
        assert!(tool(&state, "board", json!({"name": "sealed-board"})).is_ok());
    }

    // through Ask: each of the owner's keys sees as its own vault says
    let looks = [
        json!({"tool": "agent", "args": {"name": "research-agent"}}),
        answer("Here it is."),
    ];
    let open = ask(&state, &script, &a_secret, "my agents", &looks).await;
    assert!(step_result(&open, "agent").0.contains("vaulted plan"));
    let locked = ask(&state, &script, &b_secret, "my agents", &looks).await;
    let (shown, _) = step_result(&locked, "agent");
    assert!(
        shown.contains("tidy the release notes") && !shown.contains("vaulted plan"),
        "{shown}"
    );

    // a key that isn't the owner's — one allowed to ask — sees none of it
    let (_, asker) = state
        .store
        .create_api_key_scoped(
            &owner(),
            "helper",
            &[],
            None,
            Some(&KeyGrants {
                ask: true,
                ..Default::default()
            }),
        )
        .unwrap();
    for handle in ["agents", "agent", "board"] {
        let replies = [
            json!({"tool": handle, "args": {"name": "research-agent"}}),
            answer("I can't see those."),
        ];
        let theirs = ask(&state, &script, &asker, "your agents", &replies).await;
        let (result, failed) = step_result(&theirs, handle);
        assert!(failed, "{handle}: {result}");
        assert!(
            result.contains("only the owner's own questions"),
            "{result}"
        );
        assert!(!result.contains("tidy"), "{result}");
    }
    // and the read scope of such a key refuses them however they are reached
    let _theirs = ReadScope::new("key:other", None).not_the_owner().enter();
    let refused = tool(&state, "agents", json!({})).unwrap_err();
    assert!(refused
        .to_string()
        .contains("only the owner's own questions"));
}

/// READING AN AGENT'S WORDS TAINTS THE ASK, AND ITS HAND-OFF ASKS FIRST: a
/// look at the agents with no report in it leaves the ask clean, and its
/// hand-off goes as the policy says (automatic here); an agent's report
/// (through `agents` or `agent`) or an agent's board entry taints the ask,
/// so the same hand-off waits for the owner (the taint rule). A board with
/// only the owner's words taints nothing, but what it holds reaches only an
/// agent cleared for that board: the brief is cut back otherwise.
#[tokio::test(flavor = "multi_thread")]
async fn test_reading_an_agents_words_taints_the_ask_and_its_hand_off_asks_first() {
    let (state, script, _tmp) = scripted();
    let research = new_agent(&state, "research-agent", json!({}));
    charter(&state, &research, "Release research", &["changelogs"], true);
    clear_for_all(&state, &research);
    auto(&state, &research, &["read"]);
    let scout = new_agent(&state, "scout-agent", json!({}));
    let (_, admin) = admin(&state, "cli");
    let hand_off = |looks: Value| [looks, delegate("research-agent", &["read"])];
    let card = |response: &Value| response["task"]["task"].clone();

    // a clean look: the hand-off goes
    let clean = ask(
        &state,
        &script,
        &admin,
        "delegate this",
        &hand_off(json!({"tool": "agents", "args": {}})),
    )
    .await;
    let task = card(&clean);
    assert_eq!(task["status"], "queued", "{clean}");
    assert!(task["tainted"].is_null(), "{task}");

    // a report read through the roster: the agent's words
    finished_run(&state, &scout, "count the open issues", false);
    for looks in [
        json!({"tool": "agents", "args": {}}),
        json!({"tool": "agent", "args": {"name": "scout-agent"}}),
    ] {
        let response = ask(&state, &script, &admin, "delegate this", &hand_off(looks)).await;
        let task = card(&response);
        assert_eq!(task["status"], "proposed", "{response}");
        let why = task["tainted"].as_str().unwrap();
        assert!(why.contains("report"), "{why}");
        let pending = task_approvals(&state, task["id"].as_str().unwrap());
        assert_eq!(pending, 1, "the owner is asked");
    }

    // an agent's entry on a board
    let release = board(&state, "release-board", "area:work", "work");
    super::super::coordination::owner_board_write(&state, &release, None, "ship on Friday")
        .unwrap();
    agent_entry(&state, &scout, &release, "the build is green", vec![]);
    let response = ask(
        &state,
        &script,
        &admin,
        "delegate this",
        &hand_off(json!({"tool": "board", "args": {"name": "release-board"}})),
    )
    .await;
    let task = card(&response);
    assert_eq!(task["status"], "proposed", "{response}");
    assert!(
        task["tainted"].as_str().unwrap().contains("board"),
        "{task}"
    );
    assert!(
        task["brief_limited"].is_string(),
        "not cleared for the board: {task}"
    );
    assert!(
        task["taint_labels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["kind"] == "agent_words" && l["writer"] == format!("agent:{}", scout.id)),
        "the entry's own labels: {task}"
    );

    // a board holding only the owner's words: no taint — but the brief
    // reaches only an agent whose clearance names the board
    let plans = board(&state, "plans-board", "area:work", "work");
    super::super::coordination::owner_board_write(&state, &plans, None, "keep the scope small")
        .unwrap();
    let read_plans = || hand_off(json!({"tool": "board", "args": {"name": "plans-board"}}));
    let response = ask(&state, &script, &admin, "delegate this", &read_plans()).await;
    let task = card(&response);
    assert_eq!(task["status"], "queued", "{response}");
    assert!(task["tainted"].is_null(), "{task}");
    assert!(
        task["brief_limited"]
            .as_str()
            .is_some_and(|why| why.contains("plans-board")),
        "{task}"
    );
    let cleared = Clearance::check(&json!({"memory": "all", "boards": ["plans-board"]})).unwrap();
    state
        .store
        .agent_clearance_set(&owner(), &research.id, &cleared)
        .unwrap();
    let response = ask(&state, &script, &admin, "delegate this", &read_plans()).await;
    let task = card(&response);
    assert!(
        task["brief_limited"].is_null(),
        "cleared for the board: {task}"
    );
}

fn task_approvals(state: &AppState, task: &str) -> usize {
    state
        .store
        .task_approvals(task)
        .unwrap()
        .iter()
        .filter(|a| a["status"] == "pending")
        .count()
}

/// A STOPPED AGENT, OR ONE ASK MAY NOT USE, IS NEVER OFFERED: Ask's prompt
/// leaves it out, the roster handles say why it can't take work — the same
/// words the hand-off refuses with — and a hand-off naming it is refused
/// before any policy, saying so.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_stopped_agent_or_one_ask_may_not_use_is_never_offered_and_is_refused() {
    let (state, script, _tmp) = scripted();
    let helper = new_agent(&state, "helper-agent", json!({}));
    charter(&state, &helper, "Errands", &["lookups"], true);
    auto(&state, &helper, &["read"]);
    let paused = new_agent(&state, "paused-agent", json!({}));
    charter(&state, &paused, "Drafts posts", &["writing"], true);
    auto(&state, &paused, &["read"]);
    super::super::supervision::stop(&state, &paused, "checking its spend", &owner()).unwrap();
    let private = new_agent(&state, "private-agent", json!({}));
    charter(&state, &private, "Keeps the archive", &["filing"], false);
    auto(&state, &private, &["read"]);

    let prompt = crate::rlm::agents_prompt_section(&state);
    assert!(prompt.contains("helper-agent"), "{prompt}");
    for never in ["paused-agent", "private-agent"] {
        assert!(!prompt.contains(never), "{never} offered: {prompt}");
    }

    let agents = tool(&state, "agents", json!({})).unwrap();
    let line_of = |name: &str| {
        agents
            .lines()
            .find(|l| l.starts_with(&format!("- {name} ")))
            .unwrap_or_else(|| panic!("{name}: {agents}"))
            .to_string()
    };
    assert!(line_of("helper-agent").contains("Ask may use: yes"));
    let stopped = line_of("paused-agent");
    assert!(stopped.contains("STOPPED by you"), "{stopped}");
    assert!(stopped.contains("checking its spend"), "{stopped}");
    assert!(
        stopped.contains("Ask may use: no (paused-agent is stopped"),
        "{stopped}"
    );
    assert!(line_of("private-agent").contains("Ask may use: no (Ask isn't allowed"));
    let usable = tool(&state, "agents", json!({"state": "usable"})).unwrap();
    assert!(usable.contains("helper-agent"), "{usable}");
    assert!(
        !usable.contains("paused-agent") && !usable.contains("private-agent"),
        "{usable}"
    );
    let only_stopped = tool(&state, "agents", json!({"state": "stopped"})).unwrap();
    assert!(only_stopped.contains("paused-agent") && !only_stopped.contains("helper-agent"));
    let by_words = tool(&state, "agents", json!({"query": "errands"})).unwrap();
    assert!(by_words.contains("helper-agent") && !by_words.contains("paused-agent"));
    // a charter the asker can't see is never searched
    let hidden = tool(&state, "agents", json!({"query": "archive"})).unwrap();
    assert!(hidden.starts_with("no agent"), "{hidden}");
    let described = tool(&state, "agent", json!({"name": "paused-agent"})).unwrap();
    assert!(described.contains("state: STOPPED"), "{described}");

    // a hand-off naming either is refused, before any policy
    let (_, admin) = admin(&state, "cli");
    for (name, why) in [
        ("paused-agent", "is stopped"),
        ("private-agent", "Ask isn't allowed to use"),
    ] {
        let response = ask(
            &state,
            &script,
            &admin,
            "delegate this",
            &[delegate(name, &["read"])],
        )
        .await;
        let task = &response["task"]["task"];
        assert_eq!(task["status"], "refused", "{response}");
        assert_eq!(
            task["agent_id"],
            json!(if name == "paused-agent" {
                &paused.id
            } else {
                &private.id
            })
        );
        assert!(task["error"].as_str().unwrap().contains(why), "{task}");
    }
    // the one Ask may use takes it
    let response = ask(
        &state,
        &script,
        &admin,
        "delegate this",
        &[delegate("helper-agent", &["read"])],
    )
    .await;
    assert_eq!(response["task"]["task"]["status"], "queued", "{response}");
}

/// A PLAN IS POSTED ONLY BY THE OWNER'S CONFIRMATION: Ask's answer carries
/// the plan as an `action` fence, and the ask writes nothing — no entry, no
/// board, no task, no message. The owner's confirmation is a post through
/// the owner's own board route, recorded as the owner's entry; a key that
/// isn't the owner's can't make it.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_plan_is_posted_only_by_the_owners_confirmation() {
    let (state, script, _tmp) = scripted();
    let helper = new_agent(&state, "helper-agent", json!({}));
    charter(&state, &helper, "Errands", &["lookups"], true);
    let release = board(&state, "release-board", "area:work", "work");
    let (_, admin) = admin(&state, "cli");
    let plan = json!({"type": "plan", "title": "Ship the release", "board": "release-board",
                      "steps": [{"agent": "helper-agent", "do": "collect the changelog",
                                 "reports": "a list on the board"}]});
    let reply = answer(&format!(
        "Here is a plan.\n```action\n{plan}\n```\nPost it on the board when it looks right."
    ));
    let response = ask(
        &state,
        &script,
        &admin,
        "plan the release with my agents",
        &[json!({"tool": "agents", "args": {}}), reply],
    )
    .await;
    let text = response["answer"].as_str().unwrap();
    assert!(
        text.contains("```action") && text.contains("\"type\":\"plan\""),
        "{text}"
    );
    assert!(response["task"].is_null(), "{response}");
    // Ask wrote nothing
    assert_eq!(state.store.board_counts(&release.id).unwrap(), (0, 0, 0));
    assert_eq!(state.store.boards().unwrap().len(), 1);
    assert!(state.store.agent_tasks(10, true).unwrap().is_empty());
    assert_eq!(state.store.messages_held_count().unwrap(), 0);
    assert!(state.store.inbox(&helper.id, true, 10).unwrap().is_empty());

    // the owner's confirmation posts it, as the owner's entry
    let app = crate::http::router(state.clone());
    let posted = "Plan: Ship the release\n1. helper-agent — collect the changelog";
    let (_, asker) = state
        .store
        .create_api_key_scoped(
            &owner(),
            "helper",
            &[],
            None,
            Some(&KeyGrants {
                ask: true,
                ..Default::default()
            }),
        )
        .unwrap();
    let (status, _) = call(
        &app,
        "POST",
        "/v1/boards/release-board/entries",
        json!({"text": posted}),
        &asker,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "only the owner posts");
    assert_eq!(state.store.board_counts(&release.id).unwrap(), (0, 0, 0));
    let (status, body) = call(
        &app,
        "POST",
        "/v1/boards/release-board/entries",
        json!({"text": posted}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["entry"]["writer"], "owner");
    // Ask reads it back as the owner's words
    let read = tool(&state, "board", json!({"name": "release-board"})).unwrap();
    assert!(
        read.lines()
            .next()
            .unwrap()
            .ends_with(super::OWNERS_WORDS_ONLY),
        "{read}"
    );
    assert!(read.contains("collect the changelog"), "{read}");
}

/// The system prompt with its episode inventory taken out: the inventory is
/// kept per vault state for the whole process (`rlm::source_inventory`), so
/// another test's record can stand in it.
fn without_inventory(system: &str) -> String {
    let start = system
        .find("Episode inventory")
        .expect("the inventory header");
    let body = start + system[start..].find('\n').unwrap() + 1;
    let end = body + system[body..].find("\n\n").unwrap_or(0);
    format!("{}{}", &system[..body], &system[end..])
}

/// ASK'S SYSTEM PROMPT IS BYTE-STABLE: the same across the rounds of an ask
/// and between two asks with the same agents — what they are doing (tasks
/// queued, reports, a look through the roster handles) is never in it; it
/// changes only when the agents Ask may use do.
#[tokio::test(flavor = "multi_thread")]
async fn test_the_system_prompt_is_unchanged_between_asks_with_the_same_agents() {
    let (state, script, _tmp) = scripted();
    let helper = new_agent(&state, "helper-agent", json!({}));
    charter(&state, &helper, "Errands", &["lookups"], true);
    let other = new_agent(&state, "other-agent", json!({}));
    charter(&state, &other, "Drafts", &["writing"], true);
    let run = |question: &'static str| {
        let state = state.clone();
        let script = script.clone();
        async move {
            script.queue(&[
                json!({"tool": "agents", "args": {}}),
                json!({"tool": "board", "args": {}}),
                answer("Done."),
            ]);
            let before = script.systems.lock().unwrap().len();
            let ask_id = state
                .store
                .ask_start(&Actor::new("human:test"), question, None)
                .unwrap();
            crate::rlm::run_query(
                &state,
                &ask_id,
                question,
                &Actor::new("human:test"),
                &[],
                None,
            )
            .await
            .unwrap();
            script.systems.lock().unwrap()[before..].to_vec()
        }
    };
    let first = run("my agents").await;
    assert_eq!(first.len(), 3);
    assert!(first.iter().all(|s| s == &first[0]), "stable within an ask");
    assert!(
        first[0].contains("- agents {query?, state?}"),
        "the handles are listed"
    );
    // what the agents do moves; the prompt doesn't
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&helper.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .set_agent_task_status(&owner(), &task.id, "queued", None, None, None)
        .unwrap();
    let second = run("my agents").await;
    assert_eq!(without_inventory(&first[0]), without_inventory(&second[0]));
    // the agents Ask may use change: so does the prompt (at the next ask)
    super::super::supervision::stop(&state, &other, "", &owner()).unwrap();
    let third = run("my agents").await;
    assert_ne!(without_inventory(&first[0]), without_inventory(&third[0]));
    assert!(!third[0].contains("other-agent"));
}

/// The call a result tells Ask to make next, after `marker` on one of its
/// lines (`board {…}`), as its arguments.
fn next_call(result: &str, marker: &str) -> Option<Value> {
    let line = result.lines().find(|l| l.contains(marker))?;
    let rest = &line[line.find(marker)? + marker.len()..];
    let open = rest.find("board {")? + "board ".len();
    let close = open + rest[open..].find('}')?;
    Some(serde_json::from_str(&rest[open..=close]).unwrap())
}

/// A BOARD IS READ WHOLE THROUGH ASK'S HANDLE: every page fits what Ask is
/// shown of a result, so the cut never drops the newest entries or the way
/// back; paging back from the first page reaches every entry once; and a
/// long entry (a plan) or the board's own text is read whole, a stretch at
/// a time, from where the result says.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_board_is_read_whole_page_by_page_and_stretch_by_stretch() {
    let (state, _tmp) = state();
    let scout = new_agent(&state, "scout-agent", json!({}));
    let own_text: String = (0..400).map(|i| format!("w{i} ")).collect();
    let release = state
        .store
        .create_board(
            &owner(),
            &state.home,
            "release-board",
            "",
            &own_text,
            "area:work",
            "work",
        )
        .unwrap();
    // a plan the owner posted, longer than a result holds
    let plan: String = (1..=12)
        .map(|i| format!("{i}. scout-agent — step {i} {}\n", "detail ".repeat(40)))
        .collect();
    let plan_id = super::super::coordination::owner_board_write(&state, &release, None, &plan)
        .unwrap()
        .id;
    // then 21 entries of the agent's, 400 characters each
    let mut ids = vec![plan_id.clone()];
    for i in 0..21 {
        let text = format!("report {i:02} {}", "x".repeat(390));
        ids.push(agent_entry(&state, &scout, &release, &text, vec![]));
    }
    let newest = ids.last().unwrap().clone();

    // page by page, from the newest
    let mut seen: Vec<String> = Vec::new();
    let mut args = json!({"name": "release-board"});
    let mut pages = 0;
    loop {
        let result = tool(&state, "board", args.clone()).unwrap();
        pages += 1;
        assert!(
            result.len() <= crate::rlm::PREVIEW_CHARS && !result.contains("preview truncated"),
            "a page past what Ask is shown: {result}"
        );
        if pages == 1 {
            assert!(result.contains(&newest), "the newest entry: {result}");
            assert!(
                !result
                    .lines()
                    .next()
                    .unwrap()
                    .ends_with(super::OWNERS_WORDS_ONLY),
                "an agent's words are shown: {result}"
            );
        }
        for id in super::entry_ids(&result) {
            if !seen.contains(&id) {
                seen.push(id);
            }
        }
        match next_call(&result, "earlier entries:") {
            Some(next) => args = next,
            None => break,
        }
        assert!(pages < 30, "paging back never ends");
    }
    let mut want = ids.clone();
    want.sort();
    seen.sort();
    assert_eq!(seen, want, "every entry, once, by paging back");

    // the plan, whole, a stretch at a time
    let mut args = json!({"name": "release-board", "entry": plan_id});
    let mut read = String::new();
    let mut stretches = 0;
    loop {
        let result = tool(&state, "board", args.clone()).unwrap();
        stretches += 1;
        assert!(result.len() <= crate::rlm::PREVIEW_CHARS, "{result}");
        assert!(
            result
                .lines()
                .next()
                .unwrap()
                .ends_with(super::OWNERS_WORDS_ONLY),
            "the plan is the user's words: {result}"
        );
        let quoted = result.lines().nth(2).unwrap();
        read.push_str(&quoted[1..quoted.len() - 1]);
        match next_call(&result, "its text goes on:") {
            Some(next) => args = next,
            None => break,
        }
        assert!(stretches < 30, "reading on never ends");
    }
    assert!(stretches > 1, "the plan is longer than one result");
    assert_eq!(read, hearthloom_core::one_line(&plan));

    // an agent's entry read whole is that agent's words
    let one = tool(
        &state,
        "board",
        json!({"name": "release-board", "entry": newest}),
    )
    .unwrap();
    assert!(!one
        .lines()
        .next()
        .unwrap()
        .ends_with(super::OWNERS_WORDS_ONLY));
    assert!(one.contains(&"x".repeat(390)), "{one}");

    // the board's own text, whole
    let first = tool(&state, "board", json!({"name": "release-board"})).unwrap();
    let mut args = next_call(&first, "its text goes on:").expect("the text is cut on page one");
    let shown = first
        .split("its own text (the user's words):\n")
        .nth(1)
        .unwrap()
        .split("…\n")
        .next()
        .unwrap()
        .to_string();
    let mut text = shown;
    loop {
        let result = tool(&state, "board", args.clone()).unwrap();
        assert!(result.len() <= crate::rlm::PREVIEW_CHARS, "{result}");
        let body: Vec<&str> = result.lines().collect();
        let end = body
            .iter()
            .position(|l| l.starts_with("its text goes on:"))
            .unwrap_or(body.len());
        text.push_str(&body[2..end].join("\n"));
        match next_call(&result, "its text goes on:") {
            Some(next) => args = next,
            None => break,
        }
    }
    assert_eq!(text, state.store.board_text(&state.home, &release).trim());
}

/// The ids a `board` result lists are what `transcript_reads` labels.
#[test]
fn test_entry_ids_are_found_in_a_result() {
    let id = "be_0123456789ab0123456789abcdef0123";
    let text = format!(
        "- {id} · scout · 2026 · entry: \"see be_short and be_{}\"",
        "z".repeat(32)
    );
    assert_eq!(super::entry_ids(&text), vec![id.to_string()]);
}
