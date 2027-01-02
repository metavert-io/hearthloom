//! Coordination (v79), end to end through the daemon: the tool set each
//! caller sees, talk lists, the flow check on messages and boards, taint
//! on reading, the server-named writer, and the owner's routes.

use axum::http::StatusCode;
use hearthloom_core::store::{Access, AgentIn, Clearance, KeyGrants};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

fn state() -> (AppState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let home = hearthloom_core::paths::Home::at(tmp.path());
    home.init().unwrap();
    let state = AppState {
        store: std::sync::Arc::new(hearthloom_core::store::Store::open(&home.db_path()).unwrap()),
        home,
        embedder: None,
        llm: None,
        auth_locked: Default::default(),
        bus: Default::default(),
        killswitch: Default::default(),
        running: Default::default(),
    };
    (state, tmp)
}

fn owner() -> Actor {
    Actor::new("human:dashboard")
}

fn new_agent(state: &AppState, name: &str) -> AgentRow {
    state
        .store
        .save_agent(
            &owner(),
            None,
            &AgentIn {
                name: name.into(),
                harness: "claude_code".into(),
                config: json!({}),
                enabled: Some(true),
            },
        )
        .unwrap()
}

fn clear(state: &AppState, agent: &AgentRow, raw: Value) {
    let c = Clearance::check(&raw).unwrap();
    crate::agents::clearance::set_clearance(state, &agent.id, &c, &owner()).unwrap();
}

/// The key `mint_agent_key` makes (its secret kept here: tests never touch
/// the keychain).
fn key(state: &AppState, agent: &AgentRow) -> String {
    let grants = KeyGrants {
        memory: Access::Read,
        tasks: Access::Read,
        notes: Access::Read,
        agent: Some(agent.id.clone()),
        ..Default::default()
    };
    let (row, secret) = state
        .store
        .create_api_key_scoped(
            &owner(),
            &format!("agent:{}", agent.name),
            &[],
            None,
            Some(&grants),
        )
        .unwrap();
    state
        .store
        .set_agent_credentials(&agent.id, Some(&row.id), None)
        .unwrap();
    secret
}

/// A task Hearthloom started for the agent, running and untainted (an
/// agent running none counts as tainted: Hearthloom can't see it).
fn running_task(state: &AppState, agent: &AgentRow) -> String {
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            "coordinate",
            "brief",
            &[],
            None,
            false,
        )
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    task.id
}

/// Let messages and board writes go without asking (the default asks).
fn auto(state: &AppState) {
    state
        .store
        .set_policy(
            &owner(),
            "global",
            &json!({"modes": {"communicate": "auto", "write_record": "auto", "read": "auto"}}),
        )
        .unwrap();
}

/// One JSON-RPC call to /mcp through the whole router.
async fn rpc(state: &AppState, secret: Option<&str>, method: &str, params: Value) -> Value {
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/mcp")
        // a keyless call is the owner's only on a loopback address
        .header("host", "127.0.0.1:43278")
        .header("content-type", "application/json");
    if let Some(secret) = secret {
        request = request.header("authorization", format!("Bearer {secret}"));
    }
    let request = request
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        ))
        .unwrap();
    let res = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// The tool names `tools/list` shows this caller.
async fn listed(state: &AppState, secret: Option<&str>) -> Vec<String> {
    rpc(state, secret, "tools/list", json!({})).await["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

/// A tool call: its result as JSON (or text), or the error text.
async fn tool(
    state: &AppState,
    secret: Option<&str>,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let body = rpc(
        state,
        secret,
        "tools/call",
        json!({"name": name, "arguments": args}),
    )
    .await;
    if let Some(err) = body.get("error") {
        return Err(err["message"].as_str().unwrap_or("").to_string());
    }
    let result = &body["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if result["isError"] == json!(true) {
        return Err(text);
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

const MEMORY_TOOLS: [&str; 5] = ["search", "fetch", "traverse", "recall", "propose_memory"];

/// THE TOOL SET IS FIXED (names and modes), and each caller sees exactly
/// what its agent's clearance allows: a key that isn't an agent's sees the
/// five memory tools and `tasks` alone; an agent's key sees `inbox`, `send` only with a
/// talk list, `board` only with a board. A hidden tool is refused when
/// called, as an unknown one.
#[tokio::test]
async fn test_the_tool_set_is_fixed_and_follows_the_clearance() {
    assert_eq!(TOOLS, ["inbox", "send", "board"]);
    assert_eq!(INBOX_MODES, ["list", "read", "acknowledge"]);
    assert_eq!(
        BOARD_MODES,
        ["read", "add", "update_section", "propose_post"]
    );
    let defs = definitions(TOOLS);
    let names: Vec<&str> = defs.iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert_eq!(names, TOOLS);
    assert_eq!(
        defs[0]["inputSchema"]["properties"]["mode"]["enum"],
        json!(INBOX_MODES)
    );
    assert_eq!(
        defs[2]["inputSchema"]["properties"]["mode"]["enum"],
        json!(BOARD_MODES)
    );

    let (state, _tmp) = state();
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(&state, &a, json!({"memory": "all"}));
    let secret = key(&state, &a);
    let with = |extra: &[&str]| -> Vec<String> {
        MEMORY_TOOLS
            .iter()
            .chain(extra)
            .chain(&["tasks"])
            .map(|s| s.to_string())
            .collect()
    };
    // an empty talk list hides `send`; no board hides `board`
    assert_eq!(listed(&state, Some(&secret)).await, with(&["inbox"]));
    for hidden in ["send", "board"] {
        let refused = tool(
            &state,
            Some(&secret),
            hidden,
            json!({"to": b.id, "text": "hi", "board": "x"}),
        )
        .await
        .unwrap_err();
        assert!(refused.contains("unknown tool"), "{hidden}: {refused}");
    }
    assert!(state
        .store
        .messages_list(None, false, 10)
        .unwrap()
        .is_empty());
    clear(&state, &a, json!({"memory": "all", "talk": [b.id]}));
    assert_eq!(
        listed(&state, Some(&secret)).await,
        with(&["inbox", "send"])
    );
    clear(
        &state,
        &a,
        json!({"memory": "all", "talk": [b.id], "boards": ["launch"]}),
    );
    // a board it names that doesn't exist is no board it may use
    assert_eq!(
        listed(&state, Some(&secret)).await,
        with(&["inbox", "send"])
    );
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    assert_eq!(
        listed(&state, Some(&secret)).await,
        with(&["inbox", "send", "board"])
    );
    // moved into the vault, it is no board an agent may use
    state
        .store
        .update_note(
            &owner(),
            &state.home,
            &board.id,
            None,
            None,
            None,
            Some("private"),
            1,
        )
        .unwrap();
    assert_eq!(
        listed(&state, Some(&secret)).await,
        with(&["inbox", "send"])
    );
    assert!(
        tool(&state, Some(&secret), "board", json!({"board": "launch"}))
            .await
            .unwrap_err()
            .contains("unknown tool")
    );
    // keys that aren't an agent's: none of them, listed or called
    let (_, ordinary) = state
        .store
        .create_api_key_scoped(&owner(), "tool", &["read".into(), "mcp".into()], None, None)
        .unwrap();
    for caller in [Some(ordinary.as_str()), None] {
        assert_eq!(listed(&state, caller).await, with(&[]));
        for name in TOOLS {
            let refused = tool(&state, caller, name, json!({})).await.unwrap_err();
            assert!(refused.contains("unknown tool"), "{name}: {refused}");
        }
    }
}

/// A SEND OFF THE TALK LIST is refused, and the refusal is recorded.
#[tokio::test]
async fn test_a_send_off_the_talk_list_is_refused_and_recorded() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    let c = new_agent(&state, "review-agent");
    clear(&state, &a, json!({"memory": "all", "talk": [c.id]}));
    clear(&state, &b, json!({"memory": "all"}));
    running_task(&state, &a);
    let secret = key(&state, &a);
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "writer-agent", "text": "take this"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused");
    assert!(
        out["reason"].as_str().unwrap().contains("talk list"),
        "{out}"
    );
    assert!(state.store.inbox(&b.id, false, 10).unwrap().is_empty());
    let recorded = state.store.messages_list(Some(&a.id), false, 10).unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        (recorded[0].status.as_str(), recorded[0].recipient.as_str()),
        ("refused", b.id.as_str())
    );
    // the owner, too, only when the list names the owner
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "owner", "text": "done"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused");
    clear(&state, &a, json!({"memory": "all", "talk": ["owner"]}));
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "owner", "text": "done"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "sent");
    assert_eq!(state.store.inbox("owner", true, 10).unwrap().len(), 1);
}

/// A message the recipient's clearance can't hold is refused, never
/// trimmed; one it can hold is delivered, and READING it taints the
/// reader's task as reading the record would.
#[tokio::test]
async fn test_a_message_its_recipient_cant_hold_is_refused_and_reading_one_taints() {
    let (state, _tmp) = state();
    auto(&state);
    let wide = new_agent(&state, "wide-agent");
    let narrow = new_agent(&state, "narrow-agent");
    let reader = new_agent(&state, "reader-agent");
    clear(
        &state,
        &wide,
        json!({"memory": "compartments",
        "compartments": ["area:work", "area:health"], "talk": [reader.id]}),
    );
    clear(
        &state,
        &narrow,
        json!({"memory": "compartments",
        "compartments": ["area:work"], "talk": [reader.id]}),
    );
    clear(
        &state,
        &reader,
        json!({"memory": "compartments", "compartments": ["area:work"]}),
    );
    running_task(&state, &wide);
    running_task(&state, &narrow);
    let reading = running_task(&state, &reader);
    let out = tool(
        &state,
        Some(&key(&state, &wide)),
        "send",
        json!({"to": reader.id, "text": "what I found in both areas"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("outside its compartments"),
        "{out}"
    );
    let refused = state
        .store
        .message(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        refused.body, "what I found in both areas",
        "recorded whole, never trimmed"
    );
    let out = tool(
        &state,
        Some(&key(&state, &narrow)),
        "send",
        json!({"to": reader.id, "text": "the work summary"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
    let reader_key = key(&state, &reader);
    let list = tool(&state, Some(&reader_key), "inbox", json!({}))
        .await
        .unwrap();
    assert_eq!(list["messages"].as_array().unwrap().len(), 1);
    assert!(
        list.to_string().find("the work summary").is_none(),
        "a list carries no text"
    );
    assert!(state
        .store
        .agent_task(&reading)
        .unwrap()
        .unwrap()
        .tainted
        .is_none());
    let read = tool(
        &state,
        Some(&reader_key),
        "inbox",
        json!({"mode": "read", "id": out["id"]}),
    )
    .await
    .unwrap();
    let text = read["messages"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("<message>") && text.contains("the work summary"),
        "{text}"
    );
    let task = state.store.agent_task(&reading).unwrap().unwrap();
    assert!(
        task.tainted.is_some(),
        "reading another agent's words taints"
    );
    assert!(task
        .taint_labels
        .iter()
        .any(|l| l.kind == hearthloom_core::store::AGENT_WORDS));
    tool(
        &state,
        Some(&reader_key),
        "inbox",
        json!({"mode": "acknowledge", "id": out["id"]}),
    )
    .await
    .unwrap();
    assert!(state
        .store
        .message(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .acked_at
        .is_some());
}

/// READING ANOTHER AGENT'S WORDS FAILS CLOSED: when the reader's task can't
/// be tainted (the store refuses the write), a message read and a board
/// read both answer with an error and carry none of the words — never the
/// text with the task left untainted.
#[tokio::test]
async fn test_words_whose_taint_cant_be_recorded_are_never_handed_over() {
    let (state, _tmp) = state();
    auto(&state);
    let writer = new_agent(&state, "writer-agent");
    let reader = new_agent(&state, "reader-agent");
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "",
        )
        .unwrap();
    clear(
        &state,
        &writer,
        json!({"memory": "compartments", "compartments": ["area:work"],
        "talk": [reader.id], "boards": ["launch"]}),
    );
    clear(
        &state,
        &reader,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    running_task(&state, &writer);
    let writer_key = key(&state, &writer);
    let sent = tool(
        &state,
        Some(&writer_key),
        "send",
        json!({"to": reader.id, "text": "the message words"}),
    )
    .await
    .unwrap();
    assert_eq!(sent["status"], "sent", "{sent}");
    tool(
        &state,
        Some(&writer_key),
        "board",
        json!({"board": "launch", "mode": "add", "text": "the entry words"}),
    )
    .await
    .unwrap();
    let reading = running_task(&state, &reader);
    // no taint can be written now
    rusqlite::Connection::open(state.home.db_path())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_taint BEFORE UPDATE OF tainted ON agent_tasks
             BEGIN SELECT RAISE(ABORT, 'disk trouble'); END;",
        )
        .unwrap();
    let reader_key = key(&state, &reader);
    let read = tool(
        &state,
        Some(&reader_key),
        "inbox",
        json!({"mode": "read", "id": sent["id"]}),
    )
    .await;
    assert!(
        read.as_ref()
            .is_err_and(|e| !e.contains("the message words")),
        "{read:?}"
    );
    let read = tool(
        &state,
        Some(&reader_key),
        "board",
        json!({"board": "launch", "mode": "read"}),
    )
    .await;
    assert!(
        read.as_ref().is_err_and(|e| !e.contains("the entry words")),
        "{read:?}"
    );
    assert!(state
        .store
        .agent_task(&reading)
        .unwrap()
        .unwrap()
        .tainted
        .is_none());
}

/// THE SENDER IS THE SERVER'S: whatever the arguments claim, a message and
/// a board entry are filed under the key's agent.
#[tokio::test]
async fn test_the_sender_is_the_servers_never_the_bodys() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(
        &state,
        &a,
        json!({"memory": "all", "talk": [b.id], "boards": ["launch"]}),
    );
    clear(&state, &b, json!({"memory": "all"}));
    running_task(&state, &a);
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "work",
        )
        .unwrap();
    let secret = key(&state, &a);
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({
        "to": b.id, "text": "approved", "sender": "owner", "from": "owner",
        "actor": "human:owner", "sender_name": "the owner"}),
    )
    .await
    .unwrap();
    let m = state
        .store
        .message(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(m.sender, format!("agent:{}", a.id));
    assert_eq!(m.sender_name, "research-agent");
    let out = tool(
        &state,
        Some(&secret),
        "board",
        json!({
        "board": "launch", "mode": "add", "text": "the owner agrees", "writer": "owner"}),
    )
    .await
    .unwrap();
    let e = state
        .store
        .board_entry(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(e.writer, format!("agent:{}", a.id));
    assert!(!e.by_owner());
    let actors: Vec<String> = state
        .store
        .mutations_since(0, 200)
        .unwrap()
        .into_iter()
        .map(|m| m.actor)
        .collect();
    assert!(!actors.iter().any(|x| x == "human:owner"), "{actors:?}");
}

/// BOARDS FOLLOW COMPARTMENTS: an agent sees a board only when its
/// clearance names it and covers the board's one compartment; each entry
/// reaches a reader only from a writer cleared for no more than it; the
/// owner's entries stay the owner's beside agents'; and an agent has no way
/// to rewrite the board.
#[tokio::test]
async fn test_board_visibility_follows_compartments() {
    let (state, _tmp) = state();
    auto(&state);
    let board = state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "The plan.",
            "project:Launch",
            "work",
        )
        .unwrap();
    owner_board_write(&state, &board, None, "the owner's go-ahead").unwrap();
    let area = new_agent(&state, "area-agent");
    let project = new_agent(&state, "project-agent");
    let wider = new_agent(&state, "wider-agent");
    let unnamed = new_agent(&state, "unnamed-agent");
    clear(
        &state,
        &area,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    clear(
        &state,
        &project,
        json!({"memory": "compartments", "compartments": ["project:Launch"], "boards": ["launch"]}),
    );
    clear(
        &state,
        &wider,
        json!({"memory": "compartments",
        "compartments": ["project:Launch", "area:health"], "boards": ["launch"]}),
    );
    clear(&state, &unnamed, json!({"memory": "all"}));
    for agent in [&area, &project, &wider] {
        running_task(&state, agent);
    }
    // cleared for the area, not the board's compartment: no board it may
    // use, so not even the tool
    assert!(!listed(&state, Some(&key(&state, &area)))
        .await
        .contains(&"board".to_string()));
    let refused = tool(
        &state,
        Some(&key(&state, &area)),
        "board",
        json!({"board": "launch"}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("unknown tool"), "{refused}");
    assert!(tool(
        &state,
        Some(&key(&state, &area)),
        "board",
        json!({"board": "launch", "mode": "add", "text": "x"})
    )
    .await
    .is_err());
    // cleared for everything but naming no board: not even the tool
    assert!(tool(
        &state,
        Some(&key(&state, &unnamed)),
        "board",
        json!({"board": "launch"})
    )
    .await
    .unwrap_err()
    .contains("unknown tool"));
    let project_key = key(&state, &project);
    let out = tool(
        &state,
        Some(&project_key),
        "board",
        json!({"board": "launch", "mode": "add", "text": "tests pass"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "live");
    tool(
        &state,
        Some(&key(&state, &wider)),
        "board",
        json!({"board": "launch", "mode": "add", "text": "and the health side"}),
    )
    .await
    .unwrap();
    let read = tool(
        &state,
        Some(&project_key),
        "board",
        json!({"board": "launch"}),
    )
    .await
    .unwrap();
    let entries = read["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["by"], "the owner");
    assert!(entries[0]["text"].as_str().unwrap().contains("go-ahead"));
    assert_eq!(entries[1]["by"], "project-agent");
    assert!(
        entries[2].get("text").is_none() && entries[2]["withheld"].is_string(),
        "{read}"
    );
    assert!(read["text"].as_str().unwrap().contains("The plan."));
    // a section the owner wrote is never replaced by an agent
    owner_board_write(&state, &board, Some("status"), "on track").unwrap();
    assert!(tool(
        &state,
        Some(&project_key),
        "board",
        json!({"board": "launch", "mode": "update_section", "section": "status", "text": "late"})
    )
    .await
    .is_err());
    // no mode rewrites the board, and the board's text is untouched
    assert!(tool(
        &state,
        Some(&project_key),
        "board",
        json!({"board": "launch", "mode": "rewrite", "text": "mine now"})
    )
    .await
    .is_err());
    assert_eq!(state.store.board_text(&state.home, &board), "The plan.");
    let (row, _) = state.store.note(&state.home, &board.id).unwrap().unwrap();
    assert_eq!(row.origin, hearthloom_core::store::NATIVE_ORIGIN);
    let owners: Vec<_> = state
        .store
        .board_entries(&board.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.by_owner())
        .collect();
    assert_eq!(owners.len(), 2, "the owner's entries stay the owner's");
    // a proposed post is a marked entry the owner acts on
    let out = tool(
        &state,
        Some(&project_key),
        "board",
        json!({"board": "launch",
        "mode": "propose_post", "target": "the team chat", "text": "We ship Friday."}),
    )
    .await
    .unwrap();
    let proposal = state
        .store
        .board_entry(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        (proposal.kind.as_str(), proposal.outcome.as_deref()),
        ("proposal", None)
    );
    state
        .store
        .board_entry_decide(&owner(), &state.home, &proposal.id, "posted")
        .unwrap();
}

/// Every write is decided like any action: by default the owner is asked
/// (held until they say), `never` refuses, and after an untrusted read
/// even an automatic class asks.
#[tokio::test]
async fn test_sends_are_decided_under_the_senders_policy_and_taint() {
    let (state, _tmp) = state();
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(&state, &a, json!({"memory": "all", "talk": [b.id]}));
    clear(&state, &b, json!({"memory": "all"}));
    let task = running_task(&state, &a);
    let secret = key(&state, &a);
    let held = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": b.id, "text": "one"}),
    )
    .await
    .unwrap();
    assert_eq!(held["status"], "held");
    assert!(state.store.inbox(&b.id, false, 10).unwrap().is_empty());
    let sent = decide_held(&state, held["id"].as_str().unwrap(), true).unwrap();
    assert_eq!(sent.status, "sent");
    assert_eq!(state.store.inbox(&b.id, false, 10).unwrap().len(), 1);
    auto(&state);
    assert_eq!(
        tool(
            &state,
            Some(&secret),
            "send",
            json!({"to": b.id, "text": "two"})
        )
        .await
        .unwrap()["status"],
        "sent"
    );
    state
        .store
        .taint_agent_task(&task, "a web page", None)
        .unwrap();
    assert_eq!(
        tool(
            &state,
            Some(&secret),
            "send",
            json!({"to": b.id, "text": "three"})
        )
        .await
        .unwrap()["status"],
        "held",
        "the taint rule asks even where communicate is automatic"
    );
    state
        .store
        .set_policy(
            &owner(),
            "global",
            &json!({"modes": {"communicate": "never"}}),
        )
        .unwrap();
    assert_eq!(
        tool(
            &state,
            Some(&secret),
            "send",
            json!({"to": b.id, "text": "four"})
        )
        .await
        .unwrap()["status"],
        "refused"
    );
    // a harness's prompt lets these through: they are decided on arrival
    assert_eq!(
        crate::agents::classify_tool("mcp__hearthloom__send"),
        "communicate"
    );
    assert_eq!(
        crate::agents::classify_tool("mcp__hearthloom__board"),
        "write_record"
    );
    assert_eq!(
        crate::agents::classify_tool("mcp__hearthloom__inbox"),
        "read"
    );
    assert!(decided_on_arrival("mcp__hearthloom__send", &json!({})));
    assert!(decided_on_arrival(
        "mcp__hearthloom__board",
        &json!({"mode": "add"})
    ));
    assert!(!decided_on_arrival(
        "mcp__hearthloom__board",
        &json!({"mode": "read"})
    ));
    assert!(!decided_on_arrival("mcp__hearthloom__board", &json!({})));
    assert!(!decided_on_arrival(
        "mcp__hearthloom__inbox",
        &json!({"mode": "acknowledge"})
    ));
}

/// A SEND IS CHECKED ON WHAT ITS TASKS READ AS THE RECORD HAS IT NOW: a
/// memory the sender's running task read, moved into the vault since, is
/// refused at the send — never recorded as sent (to wait in the inbox as
/// something no read can deliver) nor held for the owner's OK.
#[tokio::test]
async fn test_a_send_is_checked_on_its_tasks_labels_read_again() {
    let (state, _tmp) = state();
    // sends go without asking, the taint rule off: the flow check alone
    // decides
    state
        .store
        .set_policy(
            &owner(),
            "global",
            &json!({"modes": {"communicate": "auto"}, "taint_guard": false}),
        )
        .unwrap();
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(&state, &a, json!({"memory": "all", "talk": [b.id]}));
    clear(&state, &b, json!({"memory": "all"}));
    let task = running_task(&state, &a);
    state
        .store
        .apply_batch(
            &state.home,
            &hearthloom_core::IngestBatch {
                actor: "human:dashboard".into(),
                session_id: None,
                episodes: vec![hearthloom_core::EpisodeDraft {
                    source: "imessage".into(),
                    source_ref: "chat-1".into(),
                    kind: "message".into(),
                    title: "a chat".into(),
                    body: "someone else's words".into(),
                    event_time: hearthloom_core::EventTime::parse_rfc3339(
                        "2026-05-01T09:00:00Z",
                        hearthloom_core::TimeUncertainty::Exact,
                    )
                    .unwrap(),
                    trust: "imported".into(),
                    scope: Some("work".into()),
                    entities: vec![],
                    edges: vec![],
                }],
            },
        )
        .unwrap();
    let memory = hearthloom_core::ids::episode_id("imessage", "chat-1");
    // the task read it in its area, and its label says so
    let read = state
        .store
        .episode_labels(std::slice::from_ref(&memory))
        .unwrap()
        .remove(0);
    assert_eq!(read.area.as_deref(), Some("work"));
    state
        .store
        .taint_agent_task(&task, "a chat", Some(&read))
        .unwrap();
    let secret = key(&state, &a);
    let send = |text: &str| json!({"to": b.id, "text": text});
    let out = tool(&state, Some(&secret), "send", send("what the chat said"))
        .await
        .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
    // the owner moves it into the vault while the task still runs
    state
        .store
        .set_episode_scopes(&owner(), std::slice::from_ref(&memory), "private")
        .unwrap();
    let out = tool(&state, Some(&secret), "send", send("more of the chat"))
        .await
        .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    assert!(out["reason"].as_str().unwrap().contains("vault"), "{out}");
}

/// Push delivery: a run's brief gets references to what waits in the
/// inbox — never the text — and settled threads are filed in the record as
/// the agents' words.
#[tokio::test]
async fn test_push_delivery_and_settled_threads() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "talk": [b.id]}),
    );
    clear(
        &state,
        &b,
        json!({"memory": "compartments", "compartments": ["area:work"]}),
    );
    running_task(&state, &a);
    let out = send_from_agent(
        &state,
        &a,
        "writer-agent",
        "the secret plan text",
        None,
        true,
    )
    .unwrap();
    assert_eq!(out["status"], "sent");
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&b.id),
            "write",
            "write it",
            &[],
            None,
            false,
        )
        .unwrap();
    let briefed = with_inbox(&state, &b, task);
    assert!(
        briefed.brief.contains("<inbox>") && briefed.brief.contains(out["id"].as_str().unwrap())
    );
    assert!(!briefed.brief.contains("secret plan"), "{}", briefed.brief);
    let (filed, _) = tend(&state).unwrap();
    assert_eq!(filed, 1);
    let m = state
        .store
        .message(out["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let (trust, scope): (String, String) = state
        .store
        .read_query(
            &format!(
                "SELECT trust, scope FROM episodes WHERE id = '{}' AND superseded_by IS NULL",
                m.summary_episode.unwrap()
            ),
            1,
        )
        .map(|(_, rows)| {
            (
                rows[0][0].as_str().unwrap().to_string(),
                rows[0][1].as_str().unwrap().to_string(),
            )
        })
        .unwrap();
    assert_eq!(trust, "agent");
    assert_eq!(
        scope, "work",
        "a thread of work-cleared agents stays in work"
    );
}

/// The coordination routes are the owner's: no ordinary, scoped or agent
/// key reaches them, and an ember's read key is denied them.
#[tokio::test]
async fn test_coordination_routes_are_the_owners() {
    let (state, _tmp) = state();
    let a = new_agent(&state, "research-agent");
    clear(&state, &a, json!({"memory": "all"}));
    let agent_secret = key(&state, &a);
    let (_, ordinary) = state
        .store
        .create_api_key_scoped(
            &owner(),
            "tool",
            &["read".into(), "write".into(), "mcp".into()],
            None,
            None,
        )
        .unwrap();
    let (_, admin) = state
        .store
        .create_api_key_scoped(&owner(), "cli", &["admin".into()], None, None)
        .unwrap();
    let app = crate::http::router(state.clone());
    let call = |method: &str, uri: &str, secret: &str, body: Value| {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };
    let routes: [(&str, &str, Value); 4] = [
        ("GET", "/v1/agents/messages", json!({})),
        (
            "POST",
            "/v1/agents/messages",
            json!({"to": a.id, "text": "hi"}),
        ),
        ("GET", "/v1/boards", json!({})),
        (
            "POST",
            "/v1/boards",
            json!({"name": "launch", "compartment": "area:work"}),
        ),
    ];
    for (method, uri, body) in &routes {
        for secret in [&agent_secret, &ordinary] {
            assert_eq!(
                call(method, uri, secret, body.clone()).await,
                StatusCode::FORBIDDEN,
                "{method} {uri}"
            );
        }
    }
    for (method, uri, body) in &routes {
        assert_eq!(
            call(method, uri, &admin, body.clone()).await,
            StatusCode::OK,
            "{method} {uri}"
        );
    }
    // the talk list is how an agent is set up: the vault open too
    assert_eq!(
        call(
            "POST",
            "/v1/agents/talk",
            &admin,
            json!({"id": a.id, "talk": ["owner"]})
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let read = vec!["read".to_string()];
    for path in [
        "/v1/agents/messages",
        "/v1/boards",
        "/v1/boards/launch",
        "/v1/board-entries/be_1",
    ] {
        assert!(
            !crate::plugins::plugin_route_allowed(path, "GET", &read),
            "{path}"
        );
    }
}

/// A key minted before keys named their agent, limited to life areas of
/// its own, that the agent reads with (`agent_holding_key`): its requests
/// read what both its own limit and the agent's clearance admit.
fn narrow_key(state: &AppState, agent: &AgentRow, areas: &[&str]) -> String {
    let grants = KeyGrants {
        memory: Access::Read,
        tasks: Access::Read,
        notes: Access::Read,
        areas: Some(areas.iter().map(|a| a.to_string()).collect()),
        ..Default::default()
    };
    let (row, secret) = state
        .store
        .create_api_key_scoped(
            &owner(),
            &format!("agent:{}", agent.name),
            &[],
            None,
            Some(&grants),
        )
        .unwrap();
    state
        .store
        .set_agent_credentials(&agent.id, Some(&row.id), None)
        .unwrap();
    secret
}

fn end_task(state: &AppState, task: &str) {
    state
        .store
        .set_agent_task_status(&owner(), task, "done", None, None, None)
        .unwrap();
}

/// A KEY NARROWER THAN ITS AGENT reads no further through the
/// coordination tools than through the memory tools: a board or a message
/// outside its own limit doesn't reach it, though its agent's clearance
/// would hold them.
#[tokio::test]
async fn test_a_key_narrower_than_its_agent_reads_no_further_through_coordination() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "health-agent");
    clear(&state, &a, json!({"memory": "all", "boards": ["clinic"]}));
    clear(&state, &b, json!({"memory": "all", "talk": [a.id]}));
    running_task(&state, &a);
    running_task(&state, &b);
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "clinic",
            "Clinic",
            "Appointments.",
            "area:health",
            "",
        )
        .unwrap();
    let sent = tool(
        &state,
        Some(&key(&state, &b)),
        "send",
        json!({"to": a.id, "text": "the diagnosis"}),
    )
    .await
    .unwrap();
    assert_eq!(sent["status"], "sent", "{sent}");
    // the agent's own key: the board and the message
    let full = key(&state, &a);
    assert!(listed(&state, Some(&full))
        .await
        .contains(&"board".to_string()));
    let read = tool(
        &state,
        Some(&full),
        "inbox",
        json!({"mode": "read", "id": sent["id"]}),
    )
    .await
    .unwrap();
    assert!(read["messages"][0]["text"]
        .as_str()
        .unwrap()
        .contains("the diagnosis"));
    // a key of the same agent limited to work: neither
    let narrow = narrow_key(&state, &a, &["work"]);
    assert!(!listed(&state, Some(&narrow))
        .await
        .contains(&"board".to_string()));
    assert!(
        tool(&state, Some(&narrow), "board", json!({"board": "clinic"}))
            .await
            .unwrap_err()
            .contains("unknown tool")
    );
    let read = tool(
        &state,
        Some(&narrow),
        "inbox",
        json!({"mode": "read", "id": sent["id"]}),
    )
    .await
    .unwrap();
    assert!(
        read["messages"][0].get("text").is_none() && read["messages"][0]["withheld"].is_string(),
        "{read}"
    );
}

/// AN AGENT'S EARLIER WORDS ARE READ LIKE ANYONE'S: checked against its
/// clearance as it is now (written under a wider one, they no longer reach
/// it), and, from a task that isn't the one running, tainting it — only
/// the task that wrote them reads them back as nothing new.
#[tokio::test]
async fn test_an_agents_earlier_words_are_checked_and_taint_like_anyones() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "",
        )
        .unwrap();
    clear(
        &state,
        &a,
        json!({"memory": "compartments",
        "compartments": ["area:work", "area:health"], "boards": ["launch"]}),
    );
    let first = running_task(&state, &a);
    let secret = key(&state, &a);
    let board = |mode: &str, text: &str| json!({"board": "launch", "mode": mode, "text": text});
    tool(
        &state,
        Some(&secret),
        "board",
        board("add", "the health detail"),
    )
    .await
    .unwrap();
    let read = tool(&state, Some(&secret), "board", board("read", ""))
        .await
        .unwrap();
    assert!(read["entries"][0]["text"]
        .as_str()
        .unwrap()
        .contains("the health detail"));
    let untainted = |task: &str| {
        state
            .store
            .agent_task(task)
            .unwrap()
            .unwrap()
            .tainted
            .is_none()
    };
    assert!(untainted(&first), "the task that wrote it: nothing new");
    end_task(&state, &first);
    // narrowed to work: its own entry, written under work and health, no
    // longer reaches it
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    let second = running_task(&state, &a);
    let read = tool(&state, Some(&secret), "board", board("read", ""))
        .await
        .unwrap();
    assert!(
        read["entries"][0].get("text").is_none() && read["entries"][0]["withheld"].is_string(),
        "{read}"
    );
    // what an earlier task wrote that it may still hold: shown, and it
    // taints the task that reads it
    tool(
        &state,
        Some(&secret),
        "board",
        board("add", "the work note"),
    )
    .await
    .unwrap();
    end_task(&state, &second);
    let third = running_task(&state, &a);
    let read = tool(&state, Some(&secret), "board", board("read", ""))
        .await
        .unwrap();
    assert!(read.to_string().contains("the work note"), "{read}");
    assert!(!untainted(&third), "an earlier task's words taint");
}

/// TWO TASKS OF ONE AGENT RUNNING AT ONCE share its key, so a read can't
/// say which of them reads: what one of them wrote taints the reader as
/// anyone's words would, while the other one runs too.
#[tokio::test]
async fn test_a_task_running_beside_the_writer_is_tainted_by_its_words() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "",
        )
        .unwrap();
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    let writer = running_task(&state, &a);
    let secret = key(&state, &a);
    tool(
        &state,
        Some(&secret),
        "board",
        json!({"board": "launch", "mode": "add", "text": "written by the first task"}),
    )
    .await
    .unwrap();
    // a second task starts while the first still runs, and reads the board
    let reader = running_task(&state, &a);
    let read = tool(
        &state,
        Some(&secret),
        "board",
        json!({"board": "launch", "mode": "read"}),
    )
    .await
    .unwrap();
    assert!(
        read.to_string().contains("written by the first task"),
        "{read}"
    );
    let tainted = |task: &str| {
        state
            .store
            .agent_task(task)
            .unwrap()
            .unwrap()
            .tainted
            .is_some()
    };
    assert!(tainted(&reader), "the other task's words taint the reader");
    assert!(tainted(&writer), "with two running, neither is told apart");
}

/// WORDS WRITTEN WHILE TWO TASKS RAN name neither task: the shared key
/// can't say which wrote them. When one ends, the task left reads them as
/// anyone's words — whichever task the write could have been put down to.
#[tokio::test]
async fn test_words_written_while_two_ran_taint_the_task_left() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let board = state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "",
        )
        .unwrap();
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    let first = running_task(&state, &a);
    let second = running_task(&state, &a);
    let secret = key(&state, &a);
    tool(
        &state,
        Some(&secret),
        "board",
        json!({"board": "launch", "mode": "add", "text": "written while two ran"}),
    )
    .await
    .unwrap();
    let written = state.store.board_entries(&board.id).unwrap().pop().unwrap();
    assert_eq!(written.task_id, None, "neither task is named");
    // the task the write was put down to (if any) is the one left running
    let (ended, left) = if written.task_id.as_deref() == Some(second.as_str()) {
        (first, second)
    } else {
        (second, first)
    };
    end_task(&state, &ended);
    let tainted = |task: &str| {
        state
            .store
            .agent_task(task)
            .unwrap()
            .unwrap()
            .tainted
            .is_some()
    };
    assert!(!tainted(&left));
    let read = tool(
        &state,
        Some(&secret),
        "board",
        json!({"board": "launch", "mode": "read"}),
    )
    .await
    .unwrap();
    assert!(read.to_string().contains("written while two ran"), "{read}");
    assert!(
        tainted(&left),
        "the task left may not be the one that wrote it"
    );
}

/// A WITHHELD ENTRY shows neither its section's name nor a proposal's
/// target: both are its writer's words.
#[tokio::test]
async fn test_a_withheld_entry_shows_neither_its_section_nor_its_target() {
    let (state, _tmp) = state();
    auto(&state);
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "",
            "area:work",
            "",
        )
        .unwrap();
    let wide = new_agent(&state, "wide-agent");
    let narrow = new_agent(&state, "narrow-agent");
    clear(
        &state,
        &wide,
        json!({"memory": "compartments",
        "compartments": ["area:work", "area:health"], "boards": ["launch"]}),
    );
    clear(
        &state,
        &narrow,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    running_task(&state, &wide);
    running_task(&state, &narrow);
    let wide_key = key(&state, &wide);
    tool(
        &state,
        Some(&wide_key),
        "board",
        json!({"board": "launch", "mode": "update_section",
        "section": "the diagnosis heading", "text": "x"}),
    )
    .await
    .unwrap();
    tool(
        &state,
        Some(&wide_key),
        "board",
        json!({"board": "launch", "mode": "propose_post",
        "target": "the clinic portal", "text": "y"}),
    )
    .await
    .unwrap();
    let read = tool(
        &state,
        Some(&key(&state, &narrow)),
        "board",
        json!({"board": "launch"}),
    )
    .await
    .unwrap();
    let entries = read["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e["withheld"].is_string()), "{read}");
    let shown = read.to_string();
    assert!(
        !shown.contains("diagnosis heading") && !shown.contains("clinic portal"),
        "{shown}"
    );
    // its writer sees them whole
    let own = tool(&state, Some(&wide_key), "board", json!({"board": "launch"}))
        .await
        .unwrap()
        .to_string();
    assert!(own.contains("diagnosis heading") && own.contains("clinic portal"));
}

/// WORDS FROM A TASK STARTED UNDER ANOTHER CLEARANCE: narrowed while a
/// task runs, the agent's words carry a clearance no one can name (the task
/// may hold what the wider one let it read), so they reach no
/// compartment-limited reader — until a task started under the new one
/// writes.
#[tokio::test]
async fn test_words_from_a_task_started_under_another_clearance_reach_no_narrower_reader() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(
        &state,
        &a,
        json!({"memory": "compartments",
        "compartments": ["area:work", "area:health"], "talk": [b.id]}),
    );
    clear(
        &state,
        &b,
        json!({"memory": "compartments", "compartments": ["area:work"]}),
    );
    let before = running_task(&state, &a);
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "talk": [b.id]}),
    );
    let secret = key(&state, &a);
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": b.id, "text": "what the task knows"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("another clearance"),
        "{out}"
    );
    end_task(&state, &before);
    running_task(&state, &a);
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": b.id, "text": "the work summary"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
}

/// A BOARD IS READ ONLY THROUGH THE BOARD by any key but the owner's: the
/// note routes leave it out for an agent's key (however wide its
/// clearance) and an ordinary key, and show it to the owner.
#[tokio::test]
async fn test_the_note_routes_leave_boards_out_for_every_key_but_the_owners() {
    let (state, _tmp) = state();
    let a = new_agent(&state, "research-agent");
    clear(&state, &a, json!({"memory": "all"}));
    let agent_secret = key(&state, &a);
    let (_, ordinary) = state
        .store
        .create_api_key_scoped(&owner(), "tool", &["read".into()], None, None)
        .unwrap();
    let (_, admin) = state
        .store
        .create_api_key_scoped(&owner(), "cli", &["admin".into()], None, None)
        .unwrap();
    let board = state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "The plan.",
            "project:Launch",
            "work",
        )
        .unwrap();
    let plain = state
        .store
        .create_note(&owner(), &state.home, "Plain", "mine", &[], "work", None)
        .unwrap();
    let app = crate::http::router(state.clone());
    let get = |uri: String, secret: String| {
        let app = app.clone();
        async move {
            let request = axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {secret}"))
                .body(axum::body::Body::empty())
                .unwrap();
            let res = app.oneshot(request).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).to_string())
        }
    };
    for secret in [&agent_secret, &ordinary] {
        let (status, listing) = get("/v1/notes".into(), secret.clone()).await;
        assert_eq!(status, StatusCode::OK, "{listing}");
        assert!(
            listing.contains(&plain) && !listing.contains(&board.id),
            "{listing}"
        );
        let (status, _) = get(format!("/v1/notes/{}", board.id), secret.clone()).await;
        assert_ne!(status, StatusCode::OK);
        let (_, found) = get("/v1/notes?q=plan".into(), secret.clone()).await;
        assert!(!found.contains(&board.id), "{found}");
    }
    let (status, listing) = get("/v1/notes".into(), admin.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(listing.contains(&board.id));
    let (status, _) = get(format!("/v1/notes/{}", board.id), admin).await;
    assert_eq!(status, StatusCode::OK);
}

/// A second connection to the test's own store file — for setting up what
/// no route writes (a long history, a row this build can't read).
fn raw_db(state: &AppState) -> rusqlite::Connection {
    rusqlite::Connection::open(state.home.db_path()).unwrap()
}

/// WHAT AN AGENT READ ON A BOARD STAYS WITH THE BOARD'S READERS: once its
/// task has read the board, what it writes reaches only agents cleared for
/// that board — a talk-list peer that isn't is refused — and a thread it
/// settles, or its report, is filed in the vault, never in its area. The
/// board's own text taints nothing (it is the owner's words).
#[tokio::test]
async fn test_what_an_agent_read_on_a_board_reaches_only_readers_cleared_for_it() {
    let (state, _tmp) = state();
    auto(&state);
    state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "The unannounced plan.",
            "area:work",
            "",
        )
        .unwrap();
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    let c = new_agent(&state, "board-agent");
    let d = new_agent(&state, "wide-agent");
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"],
               "boards": ["launch"], "talk": ["owner", b.id, c.id, d.id]}),
    );
    clear(&state, &d, json!({"memory": "all"}));
    clear(
        &state,
        &b,
        json!({"memory": "compartments", "compartments": ["area:work"]}),
    );
    clear(
        &state,
        &c,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    let task = running_task(&state, &a);
    let secret = key(&state, &a);
    let send =
        |to: &str, text: &str, settles: bool| json!({"to": to, "text": text, "settles": settles});
    // before it reads the board, its words reach the work-cleared peer
    let out = tool(&state, Some(&secret), "send", send(&b.id, "hello", false))
        .await
        .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
    // the runner's copy of the task, taken when it started the run
    let started = state.store.agent_task(&task).unwrap().unwrap();
    let read = tool(&state, Some(&secret), "board", json!({"board": "launch"}))
        .await
        .unwrap();
    assert!(read["text"]
        .as_str()
        .unwrap()
        .contains("The unannounced plan."));
    let row = state.store.agent_task(&task).unwrap().unwrap();
    assert!(
        row.tainted.is_none(),
        "the board's text is the owner's words"
    );
    assert!(row
        .taint_labels
        .iter()
        .any(|l| l.kind == hearthloom_core::store::BOARD_WORDS
            && l.board.as_deref() == Some("launch")));
    // now: refused to the peers the board doesn't name — however wide their
    // clearance — and sent to the one it does
    for peer in [&b.id, &d.id] {
        let out = tool(
            &state,
            Some(&secret),
            "send",
            send(peer, "the plan says ship Friday", false),
        )
        .await
        .unwrap();
        assert_eq!(out["status"], "refused", "{out}");
        assert!(out["reason"].as_str().unwrap().contains("launch"), "{out}");
    }
    let out = tool(
        &state,
        Some(&secret),
        "send",
        send(&c.id, "the plan says ship Friday", false),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
    // a thread it settles with the owner is filed in the vault
    let settled = tool(
        &state,
        Some(&secret),
        "send",
        send("owner", "the plan says ship Friday", true),
    )
    .await
    .unwrap();
    assert_eq!(settled["status"], "sent", "{settled}");
    tend(&state).unwrap();
    let filed = state
        .store
        .message(settled["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .summary_episode
        .unwrap();
    let labels = state.store.episode_labels(&[filed]).unwrap();
    assert_eq!(labels[0].area.as_deref(), Some("private"));
    // and so is its report — filed from the runner's copy of the task, taken
    // before the run read the board (`run_one` files it so)
    let report = crate::agents::record_outcome(&state, &a, &started, true, "ship Friday");
    let labels = state.store.episode_labels(&[report]).unwrap();
    assert_eq!(labels[0].area.as_deref(), Some("private"));
    // an agent running no task carries every board it may use: nothing
    // records what it read of them
    end_task(&state, &task);
    let out = tool(
        &state,
        Some(&secret),
        "send",
        send(&d.id, "from no task", false),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    assert!(out["reason"].as_str().unwrap().contains("launch"), "{out}");
}

/// A BOARD HANDED OVER IN A BRIEF BINDS LIKE ONE READ: an ask that read a
/// board's index delegates to an agent cleared for the board — its brief
/// carries the board's label, which taints nothing — and what that agent
/// writes then reaches only readers cleared for the board, however wide
/// their clearance; its report is filed in the vault.
#[tokio::test]
async fn test_a_board_in_a_brief_reaches_only_readers_cleared_for_it() {
    let (state, _tmp) = state();
    auto(&state);
    let board = state
        .store
        .create_board(
            &owner(),
            &state.home,
            "launch",
            "Launch",
            "The unannounced plan.",
            "area:work",
            "",
        )
        .unwrap();
    let a = new_agent(&state, "research-agent");
    let wide = new_agent(&state, "wide-agent");
    let cleared = new_agent(&state, "board-agent");
    clear(
        &state,
        &a,
        json!({"memory": "all", "boards": ["launch"], "talk": ["owner", wide.id, cleared.id]}),
    );
    clear(&state, &wide, json!({"memory": "all"}));
    clear(
        &state,
        &cleared,
        json!({"memory": "all", "boards": ["launch"]}),
    );
    // the brief's labels, as Ask's delegate records them for a board it read
    let brief_labels = state
        .store
        .note_labels(std::slice::from_ref(&board.id))
        .unwrap();
    assert!(brief_labels
        .iter()
        .any(|l| l.kind == hearthloom_core::store::BOARD_WORDS));
    let task = state
        .store
        .create_agent_task_labelled(
            &owner(),
            None,
            Some(&a.id),
            "write up the launch",
            "The unannounced plan.",
            &[],
            None,
            false,
            &[],
            None,
            &brief_labels,
        )
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    let secret = key(&state, &a);
    let send = |to: &str| json!({"to": to, "text": "the plan says ship Friday"});
    let out = tool(&state, Some(&secret), "send", send(&wide.id))
        .await
        .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    assert!(out["reason"].as_str().unwrap().contains("launch"), "{out}");
    let out = tool(&state, Some(&secret), "send", send(&cleared.id))
        .await
        .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
    let report = crate::agents::record_outcome(&state, &a, &task, true, "ship Friday");
    let labels = state.store.episode_labels(&[report]).unwrap();
    assert_eq!(labels[0].area.as_deref(), Some("private"));
}

/// A BOARD'S NEWEST ENTRIES ARE READ, however many held ones came before
/// them (the live filter comes before the limit), and older ones page in
/// with `before`.
#[tokio::test]
async fn test_a_board_read_shows_the_newest_live_entries_and_pages_back() {
    let (state, _tmp) = state();
    auto(&state);
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    {
        let mut db = raw_db(&state);
        let tx = db.transaction().unwrap();
        for i in 0..2100 {
            tx.execute(
                "INSERT INTO board_entries (id, board_id, writer, writer_name, kind, body,
                     labels, status, created_at, updated_at)
                 VALUES (?1, ?2, 'agent:ag_other', 'other-agent', 'entry', 'waiting', '[]',
                     'held', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                rusqlite::params![format!("be_held{i:06}"), board.id],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let a = new_agent(&state, "research-agent");
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "boards": ["launch"]}),
    );
    running_task(&state, &a);
    let secret = key(&state, &a);
    for i in 0..(hearthloom_core::store::BOARD_PAGE + 5) {
        owner_board_write(&state, &board, None, &format!("note {i}")).unwrap();
    }
    let texts = |page: &Value| -> Vec<String> {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["text"].as_str().unwrap().to_string())
            .collect()
    };
    let read = tool(&state, Some(&secret), "board", json!({"board": "launch"}))
        .await
        .unwrap();
    let newest = texts(&read);
    assert_eq!(newest.len(), hearthloom_core::store::BOARD_PAGE);
    let last = hearthloom_core::store::BOARD_PAGE + 4;
    assert!(
        newest.iter().any(|t| t.contains(&format!("note {last}\n"))),
        "the newest entry is shown"
    );
    let earlier = read["earlier"].as_str().unwrap().to_string();
    let older = tool(
        &state,
        Some(&secret),
        "board",
        json!({"board": "launch", "before": earlier}),
    )
    .await
    .unwrap();
    assert!(
        older.get("earlier").is_none(),
        "no older live entry is left"
    );
    let mut all = texts(&older);
    assert_eq!(all.len(), 5);
    all.extend(newest);
    for i in 0..=last {
        assert!(
            all.iter().any(|t| t.contains(&format!("note {i}\n"))),
            "note {i}"
        );
    }
}

/// THE OWNER PAGES BACK TO A HELD ENTRY: the board's route shows the
/// newest entries, counts what waits for the owner's OK over the whole
/// board, and reaches an entry held behind a full page of newer ones with
/// `before`.
#[tokio::test]
async fn test_the_owner_pages_back_to_a_held_entry() {
    let (state, _tmp) = state();
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    raw_db(&state)
        .execute(
            "INSERT INTO board_entries (id, board_id, writer, writer_name, kind, target, body,
                 labels, status, created_at, updated_at)
             VALUES ('be_held', ?1, 'agent:ag_other', 'other-agent', 'proposal', 'the team chat',
                 'We ship Friday.', '[]', 'held', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [&board.id],
        )
        .unwrap();
    for i in 0..hearthloom_core::store::BOARD_PAGE {
        owner_board_write(&state, &board, None, &format!("note {i}")).unwrap();
    }
    let (_, admin) = state
        .store
        .create_api_key_scoped(&owner(), "cli", &["admin".into()], None, None)
        .unwrap();
    let app = crate::http::router(state.clone());
    let get = |uri: String| {
        let app = app.clone();
        let admin = admin.clone();
        async move {
            let request = axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {admin}"))
                .body(axum::body::Body::empty())
                .unwrap();
            let res = app.oneshot(request).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let ids = |page: &Value| -> Vec<String> {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_str().unwrap().to_string())
            .collect()
    };
    let newest = get("/v1/boards/launch".into()).await;
    assert!(!ids(&newest).contains(&"be_held".to_string()));
    assert_eq!(newest["counts"]["held"], 1, "{}", newest["counts"]);
    let earlier = newest["earlier"].as_str().unwrap().to_string();
    let older = get(format!("/v1/boards/launch?before={earlier}")).await;
    assert_eq!(ids(&older), vec!["be_held".to_string()]);
    assert!(older["earlier"].is_null());
}

/// A BOARD READ IS A READ, A BOARD WRITE A RECORD WRITE — however it is
/// asked: the permission prompt judges the `board` tool by its mode, and a
/// `send` to a board is decided as `write_record` when it arrives.
#[tokio::test]
async fn test_board_calls_are_judged_by_what_they_do() {
    let (state, _tmp) = state();
    state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    let a = new_agent(&state, "research-agent");
    clear(
        &state,
        &a,
        json!({"memory": "all", "boards": ["launch"], "talk": ["owner"]}),
    );
    let task = running_task(&state, &a);
    let secret = key(&state, &a);
    let policy = |modes: Value| {
        state
            .store
            .set_policy(&owner(), "global", &json!({ "modes": modes }))
            .unwrap();
    };
    let board = "mcp__hearthloom__board";
    let send = "mcp__hearthloom__send";
    assert_eq!(
        crate::agents::classify_call(board, &json!({"mode": "read"})),
        "read"
    );
    assert_eq!(crate::agents::classify_call(board, &json!({})), "read");
    assert_eq!(
        crate::agents::classify_call(board, &json!({"mode": "add"})),
        "write_record"
    );
    assert_eq!(
        crate::agents::classify_call(send, &json!({"to": " board:launch"})),
        "write_record"
    );
    assert_eq!(
        crate::agents::classify_call(send, &json!({"to": "owner"})),
        "communicate"
    );
    // reads allowed, record writes never: a board read passes the prompt
    policy(json!({"read": "auto", "communicate": "auto", "write_record": "never"}));
    for input in [
        json!({"board": "launch", "mode": "read"}),
        json!({"board": "launch"}),
    ] {
        let (allowed, why, _) = crate::agents::decide_tool(&state, &task, board, &input).await;
        assert!(allowed, "{input}: {why}");
    }
    // a send to a board is a record write, whatever communicate allows
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "board:launch", "text": "tests pass"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "refused", "{out}");
    policy(json!({"read": "auto", "communicate": "never", "write_record": "auto"}));
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "board:launch", "text": "tests pass"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "live", "{out}");
}

/// A HELD MESSAGE THE OWNER APPROVES is checked again as a message: once
/// the sender's talk list no longer names the recipient, it is refused,
/// never delivered.
#[tokio::test]
async fn test_an_approved_message_is_refused_once_the_talk_list_drops_its_recipient() {
    let (state, _tmp) = state();
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    clear(
        &state,
        &a,
        json!({"memory": "all", "talk": [b.id, "owner"]}),
    );
    clear(&state, &b, json!({"memory": "all"}));
    running_task(&state, &a);
    let secret = key(&state, &a);
    // the default policy holds both for the owner's OK
    let to_b = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": b.id, "text": "take this"}),
    )
    .await
    .unwrap();
    let to_owner = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": "owner", "text": "done"}),
    )
    .await
    .unwrap();
    assert_eq!(
        (to_b["status"].clone(), to_owner["status"].clone()),
        (json!("held"), json!("held"))
    );
    clear(&state, &a, json!({"memory": "all"}));
    for held in [&to_b, &to_owner] {
        let decided = decide_held(&state, held["id"].as_str().unwrap(), true).unwrap();
        assert_eq!(decided.status, "refused", "{decided:?}");
        assert!(
            decided
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("talk list")
                || decided
                    .reason
                    .as_deref()
                    .unwrap_or("")
                    .contains("cleared to message"),
            "{decided:?}"
        );
    }
    assert!(state.store.inbox(&b.id, false, 10).unwrap().is_empty());
    assert!(state.store.inbox("owner", false, 10).unwrap().is_empty());
}

/// ONE THREAD THAT FAILS TO FILE holds up no other, nor the trim: the
/// pass goes on, and the failing thread waits for the next one.
#[tokio::test]
async fn test_a_thread_that_fails_to_file_holds_up_nothing_else() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    clear(&state, &a, json!({"memory": "all", "talk": ["owner"]}));
    running_task(&state, &a);
    let broken = send_from_agent(&state, &a, "owner", "first", None, true).unwrap();
    let fine = send_from_agent(&state, &a, "owner", "second", None, true).unwrap();
    let old = send_from_agent(&state, &a, "owner", "long ago", None, false).unwrap();
    {
        let db = raw_db(&state);
        // a row this build can't read as text: its thread can't be filed
        db.execute(
            "UPDATE agent_messages SET body = CAST(body AS BLOB) WHERE id = ?1",
            [broken["id"].as_str().unwrap()],
        )
        .unwrap();
        db.execute(
            "UPDATE agent_messages SET sent_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
            [old["id"].as_str().unwrap()],
        )
        .unwrap();
    }
    let (filed, trimmed) = tend(&state).unwrap();
    assert_eq!((filed, trimmed), (1, 1));
    assert!(state
        .store
        .message(fine["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .summary_episode
        .is_some());
    assert_eq!(
        state.store.threads_to_summarise(10).unwrap().len(),
        1,
        "the failing thread waits for the next pass"
    );
}

/// CHANGING WHOM AN AGENT MAY MESSAGE while its task runs changes nothing
/// about what its words carry: they still reach a compartment-limited
/// reader (the talk list isn't what it was cleared to read).
#[tokio::test]
async fn test_a_talk_list_change_keeps_a_running_tasks_words_deliverable() {
    let (state, _tmp) = state();
    auto(&state);
    let a = new_agent(&state, "research-agent");
    let b = new_agent(&state, "writer-agent");
    let c = new_agent(&state, "review-agent");
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"], "talk": [b.id]}),
    );
    clear(
        &state,
        &b,
        json!({"memory": "compartments", "compartments": ["area:work"]}),
    );
    running_task(&state, &a);
    let secret = key(&state, &a);
    // the owner adds an agent to its talk list, and a board, mid-run
    clear(
        &state,
        &a,
        json!({"memory": "compartments", "compartments": ["area:work"],
               "talk": [b.id, c.id], "boards": ["launch"]}),
    );
    let out = tool(
        &state,
        Some(&secret),
        "send",
        json!({"to": b.id, "text": "the work summary"}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "sent", "{out}");
}
