//! Supervision (v80), end to end through the daemon: the stop switch — what
//! it ends, what it holds, who may throw it, how it reaches the node that
//! hosts the agent — and the owner's views (the roster and the digest)
//! under the vault rules.

use axum::http::StatusCode;
use hearthloom_core::store::{Access, KeyGrants, STOPPED_WHY};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::order_tests::{
    auto, clear_for_all, daily, new_agent, order_in, owner, packed, procedure_order, repo,
    set_enabled, set_envelope, state, state_at, sync,
};
use super::orders;
use super::*;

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

/// An admin key — the owner's own hand — as (its id, its secret).
pub(super) fn admin(state: &AppState, name: &str) -> (String, String) {
    let (row, secret) = state
        .store
        .create_api_key_scoped(&owner(), name, &["admin".into()], None, None)
        .unwrap();
    (row.id, secret)
}

/// Open the vault for the viewer that key reads as.
pub(super) fn unlock(state: &AppState, key_id: &str) {
    let _me = hearthloom_core::store::enter_viewer(&format!("key:{key_id}"));
    state.store.vault_unlock(5);
}

/// The key `mint_agent_key` makes for the agent (its secret kept here:
/// tests never touch the keychain).
fn agent_key(state: &AppState, agent: &AgentRow) -> String {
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

fn mcp_list() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
}

fn queued_task(state: &AppState, agent: &AgentRow, request: &str) -> AgentTaskRow {
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            request,
            request,
            &[],
            None,
            false,
        )
        .unwrap();
    state
        .store
        .set_agent_task_status(&owner(), &task.id, "queued", None, None, None)
        .unwrap()
}

fn status_of(state: &AppState, task: &str) -> String {
    state.store.agent_task(task).unwrap().unwrap().status
}

/// STOPPING ENDS EVERYTHING OF THE AGENT, A RUNNING PROCEDURE INCLUDED: its
/// process and every process it started end, its queued task is cancelled,
/// its proposed task too (the approval waiting on it denied), and its
/// standing orders are paused — through the router, by the owner, with the
/// vault locked.
#[tokio::test]
async fn test_a_stop_ends_its_running_procedure_and_everything_waiting() {
    let (state, tmp) = state();
    envelope::pretend_sandbox_for_test(Some(false));
    let work = tmp.path().join("work");
    let commit = repo(
        &work,
        "sleep 30 &\necho $! > \"$HEARTHLOOM_WORKDIR/child.pid\"\nwait\necho finished",
    );
    let agent = new_agent(&state, "research-agent", json!({"workdir": work}));
    set_envelope(&state, &agent, json!({"network": "none", "sandbox": false}));
    let agent = state.store.agent(&agent.id).unwrap().unwrap();
    auto(&state, &agent, &["files", "web", "other", "read"]);
    let_ask_use(&state, &agent.id);
    let order = procedure_order(&state, &agent, &commit);
    let mut second = order_in(&state, &agent, daily(), None);
    second.name = "weekly-notes".into();
    let second = state.store.order_create(&owner(), &second).unwrap();

    // the procedure runs
    let run = orders::fire(
        &state,
        &state.store.order(&order.id).unwrap().unwrap(),
        &agent,
        "now",
        "2026-11-15T10:00:00Z",
        None,
    )
    .unwrap()
    .expect("a run was made");
    assert_eq!(run.status, "queued", "{:?}", run.error);
    let runner = tokio::spawn(run_one_for_test(state.clone(), agent.clone(), run.clone()));
    let child_pid = work.join("child.pid");
    for _ in 0..200 {
        if child_pid.exists() && status_of(&state, &run.id) == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(status_of(&state, &run.id), "running");
    let pid: i32 = std::fs::read_to_string(&child_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only asks whether the process exists
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive());
    // a task waiting in the queue, and one waiting for the owner's OK
    let queued = queued_task(&state, &agent, "tidy the release notes");
    let proposed = propose(
        &state,
        None,
        false,
        "write to the mailing list",
        "brief",
        &["communicate".into()],
        Some("research-agent"),
        None,
    )
    .unwrap();
    let proposed_id = proposed["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(status_of(&state, &proposed_id), "proposed");
    let waiting: Vec<String> = state
        .store
        .task_approvals(&proposed_id)
        .unwrap()
        .iter()
        .filter(|a| a["status"] == "pending")
        .map(|a| a["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(waiting.len(), 1);

    // the owner stops it, the vault locked
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/stop",
        json!({"id": "research-agent", "why": "checking what it spends"}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["running_stopped"], 1, "{body}");
    assert_eq!(body["cancelled"], 3, "{body}");
    assert_eq!(body["orders_paused"], 2, "{body}");
    assert_eq!(body["approvals_denied"], 1, "{body}");

    // the running procedure ends — its whole process group with it
    tokio::time::timeout(std::time::Duration::from_secs(15), runner)
        .await
        .expect("the run ended")
        .unwrap();
    envelope::pretend_sandbox_for_test(None);
    let ended = state.store.agent_task(&run.id).unwrap().unwrap();
    assert_eq!(ended.status, "cancelled");
    assert_eq!(ended.error.as_deref(), Some(STOPPED_WHY));
    let mut gone = false;
    for _ in 0..40 {
        if !alive() {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if !gone {
        // SAFETY: the test's own leftover child
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(gone, "a process the procedure started outlived the stop");
    // everything waiting ended too
    assert_eq!(status_of(&state, &queued.id), "cancelled");
    assert_eq!(status_of(&state, &proposed_id), "cancelled");
    assert_eq!(
        state.store.approval(&waiting[0]).unwrap().unwrap()["status"],
        "denied"
    );
    for o in [&order, &second] {
        assert!(!state.store.order(&o.id).unwrap().unwrap().enabled);
    }
    // the card says so, and why
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    let card = &roster["agents"][0];
    assert_eq!(card["stopped"]["why"], "checking what it spends");
    assert_eq!(card["running"], json!([]));
    assert_eq!(card["queued"], json!([]));
}

/// Is process `pid` still there? (signal 0 only asks)
fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 sends nothing
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Wait up to four seconds for process `pid` to end; kill it if it didn't
/// (a test's own leftover). Whether it ended.
async fn ends(pid: i32) -> bool {
    for _ in 0..40 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    // SAFETY: the test's own leftover child
    unsafe { libc::kill(pid, libc::SIGKILL) };
    false
}

/// A STOP ENDS A CLAUDE CODE RUN AND EVERY PROCESS IT STARTED: a command
/// it left running in the background goes with it — the run leads a
/// session of its own, whose group the bridge kills.
#[tokio::test]
async fn test_a_stop_ends_a_claude_code_run_and_every_process_it_started() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let child_pid = work.join("child.pid");
    // a stand-in claude: it starts a command in the background, as a Bash
    // tool call can, and waits
    let fake = tmp.path().join("claude.sh");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nsleep 60 >/dev/null 2>&1 &\necho $! > '{}'\nwait\n",
            child_pid.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let agent = new_agent(
        &state,
        "research-agent",
        json!({"workdir": work, "claude_path": fake}),
    );
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    let run = {
        let (state, agent, task) = (state.clone(), agent.clone(), task.clone());
        tokio::spawn(async move {
            let seat = claude_pool::Seat {
                account: None,
                config_dir: None,
                api_key: None,
            };
            claude_code::run(&state, &agent, &task, "tok", &seat).await
        })
    };
    let mut pid = None;
    for _ in 0..100 {
        if let Some(p) = std::fs::read_to_string(&child_pid)
            .ok()
            .and_then(|p| p.trim().parse::<i32>().ok())
        {
            pid = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let pid = pid.expect("the stand-in started its background command");
    assert!(alive(pid));

    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/stop",
        json!({"id": agent.id}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["running_stopped"], 1, "{body}");
    assert!(body["not_ended"].is_null(), "the daemon ends it itself");
    let ended = tokio::time::timeout(std::time::Duration::from_secs(10), run)
        .await
        .expect("the run ended")
        .unwrap();
    assert!(
        ended.unwrap_err().to_string().contains("stopped"),
        "the bridge saw the stop"
    );
    assert!(
        ends(pid).await,
        "a process the run started outlived the stop"
    );
}

/// A CLAUDE CODE RUN THAT ENDS ON ITS OWN TAKES WHAT IT LEFT RUNNING WITH
/// IT: a command it left in the background (its output closed) is ended
/// with the run's group — signalled while the run's process is ended but
/// not yet waited on, so the group's id is still the run's.
#[tokio::test]
async fn test_a_claude_code_run_that_ends_on_its_own_takes_its_background_command_with_it() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let child_pid = work.join("child.pid");
    let fake = tmp.path().join("claude.sh");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nsleep 60 >/dev/null 2>&1 &\necho $! > '{}'\n\
             echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"done\"}}'\n",
            child_pid.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let agent = new_agent(
        &state,
        "research-agent",
        json!({"workdir": work, "claude_path": fake}),
    );
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    let seat = claude_pool::Seat {
        account: None,
        config_dir: None,
        api_key: None,
    };
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        claude_code::run(&state, &agent, &task, "tok", &seat),
    )
    .await
    .expect("the run ended");
    assert_eq!(out.unwrap(), "done");
    let pid: i32 = std::fs::read_to_string(&child_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        ends(pid).await,
        "a command the run left running outlived it"
    );
}

/// A STOP ENDS A HERMES EXCHANGE: the request waiting on Hermes is dropped
/// and its connection closed. A turn already sent to OpenClaw can't be
/// ended from here — the stop's answer and the card say so, as they say of
/// Hermes what it may still finish.
#[tokio::test]
async fn test_a_stop_closes_a_hermes_request_and_says_what_it_cant_end() {
    let (state, _tmp) = state();
    // a Hermes that takes the request and never answers; it reports when
    // its caller closed the connection
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (accepted_tx, accepted) = tokio::sync::oneshot::channel::<()>();
    let (closed_tx, closed) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = accepted_tx.send(());
        let mut buf = [0u8; 4096];
        loop {
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = closed_tx.send(());
    });
    let made = |name: &str, harness: &str, config: Value| {
        let agent = state
            .store
            .save_agent(
                &owner(),
                None,
                &hearthloom_core::store::AgentIn {
                    name: name.into(),
                    harness: harness.into(),
                    config,
                    enabled: Some(true),
                },
            )
            .unwrap();
        publish_all(&state);
        agent
    };
    let hermes = made(
        "hermes-agent",
        "hermes",
        json!({"url": format!("http://127.0.0.1:{port}"), "timeout_secs": 600}),
    );
    let claw = made("claw-agent", "openclaw", json!({}));
    let running = |agent: &AgentRow| {
        let task = state
            .store
            .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
            .unwrap();
        state
            .store
            .start_agent_task_run(&owner(), &task.id, &agent.harness, None, None)
            .unwrap();
        task
    };
    let hermes_task = running(&hermes);
    let run = {
        let (state, hermes, task) = (state.clone(), hermes.clone(), hermes_task.clone());
        tokio::spawn(async move { hermes::run(&state, &hermes, &task).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), accepted)
        .await
        .expect("Hermes was asked")
        .unwrap();

    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/stop",
        json!({"id": hermes.id}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["not_ended"].as_str().unwrap().contains("Hermes"),
        "{body}"
    );
    let ended = tokio::time::timeout(std::time::Duration::from_secs(60), run)
        .await
        .expect("the bridge let go of the request")
        .unwrap();
    assert!(ended.unwrap_err().to_string().contains("stopped"));
    tokio::time::timeout(std::time::Duration::from_secs(60), closed)
        .await
        .expect("the connection to Hermes was closed")
        .unwrap();

    // OpenClaw: a turn already sent runs there — the stop says so
    running(&claw);
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/stop",
        json!({"id": claw.id}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["running_stopped"], 1);
    assert!(
        body["not_ended"]
            .as_str()
            .unwrap()
            .contains("only OpenClaw can end"),
        "{body}"
    );
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    for (agent, says) in [(&hermes, "Hermes"), (&claw, "OpenClaw")] {
        let card = roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == json!(agent.id))
            .unwrap();
        assert!(
            card["stopped"]["reach"].as_str().unwrap().contains(says),
            "{card}"
        );
    }
}

/// A STOPPED AGENT TAKES NOTHING UNTIL THE OWNER STARTS IT: no key, no Ask
/// hand-off, no task started (one that arrives queued is cancelled), no
/// dispatch, no order run or resume, no approval of its work; messages to
/// it wait. Only the owner stops (the vault may stay shut) and starts (the
/// vault open); a start lifts the hold and leaves its orders paused.
#[tokio::test]
async fn test_a_stopped_agent_takes_nothing_until_the_owner_starts_it() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    clear_for_all(&state, &agent);
    let_ask_use(&state, &agent.id);
    auto(&state, &agent, &["read"]);
    let secret = agent_key(&state, &agent);
    let (admin_id, admin) = admin(&state, "cli");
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
    let order = state
        .store
        .order_create(&owner(), &order_in(&state, &agent, daily(), None))
        .unwrap();
    let app = crate::http::router(state.clone());
    let (status, _) = call(&app, "POST", "/mcp", mcp_list(), &secret).await;
    assert_eq!(status, StatusCode::OK, "its key works before the stop");

    // only the owner stops it or starts it
    for key in [&secret, &ordinary] {
        for uri in ["/v1/agents/stop", "/v1/agents/start"] {
            let (status, _) = call(&app, "POST", uri, json!({"id": agent.id}), key).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
        }
    }
    assert!(!state.store.agent_stopped(&agent.id));
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/stop",
        json!({"id": agent.id}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(state.store.agent_stopped(&agent.id));

    // its key reads and writes nothing (refused, not revoked)
    let (status, _) = call(&app, "POST", "/mcp", mcp_list(), &secret).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(state
        .store
        .agent(&agent.id)
        .unwrap()
        .unwrap()
        .key_id
        .is_some());
    // Ask can't hand it work: naming it is refused, saying why; not naming
    // it picks no agent
    let named = propose(
        &state,
        None,
        false,
        "summarise the notes",
        "b",
        &["read".into()],
        Some("research-agent"),
        None,
    )
    .unwrap();
    assert_eq!(named["task"]["status"], "refused");
    assert!(named["task"]["error"]
        .as_str()
        .unwrap()
        .contains("is stopped"));
    let unnamed = propose(
        &state,
        None,
        false,
        "summarise the notes",
        "b",
        &["read".into()],
        None,
        None,
    )
    .unwrap();
    assert!(unnamed["agent"].is_null(), "{unnamed}");
    // a task that arrives queued (another node made it) never starts
    let arrived = queued_task(&state, &agent, "from the other node");
    assert!(matches!(
        state
            .store
            .start_agent_task(
                &owner(),
                &arrived.id,
                &node_id(&state),
                "here",
                false,
                "claude_code"
            )
            .unwrap(),
        hearthloom_core::store::TaskStart::Cancelled(_)
    ));
    assert_eq!(status_of(&state, &arrived.id), "cancelled");
    // a task handed to it is refused before any policy
    let handed = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    dispatch(&state, &owner(), &agent, &handed, false).unwrap();
    assert_eq!(status_of(&state, &handed.id), "refused");
    // its orders don't run, and stay off
    assert!(orders::run_now(&state, &order)
        .unwrap_err()
        .to_string()
        .contains("stopped"));
    assert!(set_enabled(&state, &order, true)
        .unwrap_err()
        .to_string()
        .contains("stopped"));
    let enabled = {
        // an older node switched it on: still no run is made
        let mut input = order_in(&state, &agent, daily(), None);
        input.name = "switched-on-elsewhere".into();
        state.store.order_create(&owner(), &input).unwrap()
    };
    assert!(orders::fire(
        &state,
        &enabled,
        &agent,
        "now",
        "2026-11-15T10:00:00Z",
        None
    )
    .unwrap()
    .is_none());
    // an approval of its work is refused
    let pending = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    let approval = state
        .store
        .add_approval(
            &pending.id,
            "dispatch",
            None,
            "s",
            &json!({}),
            "pending",
            None,
        )
        .unwrap();
    assert!(decide_approval(&state, &approval, true, "human:dashboard")
        .unwrap_err()
        .to_string()
        .contains("stopped"));
    // messages to it wait in its inbox
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/messages",
        json!({"to": agent.id, "text": "when you're back, read the notes"}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["waits_for_start"], true);
    assert_eq!(state.store.inbox(&agent.id, true, 10).unwrap().len(), 1);

    // starting needs the vault open
    let (status, _) = call(
        &app,
        "POST",
        "/v1/agents/start",
        json!({"id": agent.id}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(state.store.agent_stopped(&agent.id));
    unlock(&state, &admin_id);
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/start",
        json!({"id": "research-agent"}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!state.store.agent_stopped(&agent.id));
    // the hold is lifted: its key, Ask's hand-off and its messages
    let (status, _) = call(&app, "POST", "/mcp", mcp_list(), &secret).await;
    assert_eq!(status, StatusCode::OK);
    let again = propose(
        &state,
        None,
        false,
        "summarise the notes",
        "b",
        &["read".into()],
        Some("research-agent"),
        None,
    )
    .unwrap();
    assert_ne!(again["task"]["status"], "refused", "{again}");
    // its orders stay paused until the owner resumes them
    assert!(!state.store.order(&order.id).unwrap().unwrap().enabled);
    assert!(set_enabled(&state, &order, true).unwrap().enabled);
}

/// THE STOP SYNCS AND HOLDS ACROSS VERSIONS: stopped on a node that
/// doesn't host the agent, the host hears it on the agents leg and ends
/// what runs there on its next tick; an older peer's governance row (no
/// stop, a later policy stamp) never starts it again, nor does an older
/// peer's queued task; a page sent again carries the stop past a cursor;
/// the start syncs the same way.
#[tokio::test]
async fn test_the_stop_syncs_and_an_older_peers_row_never_starts_the_agent() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let other = state_at(&tmp.path().join("other"));
    assert_ne!(node_id(&host), node_id(&other));
    let agent = new_agent(&host, "research-agent", json!({}));
    sync(&host, &other);
    let running = host
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    host.store
        .start_agent_task_run(&owner(), &running.id, "claude_code", None, None)
        .unwrap();
    let queued = queued_task(&host, &agent, "next");

    // stopped where it doesn't live
    let there = supervision::find(&other, "research-agent").unwrap();
    supervision::stop(&other, &there, "", &owner()).unwrap();
    assert!(other.store.agent_stopped(&agent.id));
    assert!(!host.store.agent_stopped(&agent.id));
    // one sync of the agents leg, then the host's tick
    host.store
        .agents_sync_apply(&other.store.agents_sync_export("").unwrap())
        .unwrap();
    assert!(host.store.agent_stopped(&agent.id));
    supervision::enforce(&host);
    assert_eq!(status_of(&host, &running.id), "cancelled");
    assert_eq!(status_of(&host, &queued.id), "cancelled");

    // an older peer's row: a policy edit stamped later, no stop at all
    let later = (chrono::Utc::now() + chrono::Duration::hours(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    host.store
        .agents_sync_apply(&json!({"governance": [{
            "id": agent.id, "policy": "{\"modes\":{\"read\":\"auto\"}}", "updated_at": later,
        }]}))
        .unwrap();
    assert!(
        host.store.agent_stopped(&agent.id),
        "its row never starts it"
    );
    assert_eq!(
        host.store.agent_policy_overrides(&agent.id).unwrap()["modes"]["read"],
        "auto",
        "the policy edit itself still lands"
    );
    // an older peer's queued task for it never starts
    let now = hearthloom_core::time::now_utc();
    host.store
        .agents_sync_apply(&json!({"tasks": [{
            "id": "at_from_older_node", "agent_id": agent.id, "request": "r", "brief": "b",
            "classes": "[]", "sensitive": 0, "status": "queued", "actions": 0,
            "created_at": now, "updated_at": now,
        }]}))
        .unwrap();
    assert!(matches!(
        host.store
            .start_agent_task(
                &owner(),
                "at_from_older_node",
                &node_id(&host),
                "host",
                false,
                "claude_code"
            )
            .unwrap(),
        hearthloom_core::store::TaskStart::Cancelled(_)
    ));
    // a node whose cursor is past the page that carried it gets it again
    let page = other.store.agents_sync_export("9999").unwrap();
    assert!(
        page["governance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == json!(agent.id) && g["stop"].is_string()),
        "{page}"
    );

    // the start travels the same way
    supervision::start(&other, &there, &owner()).unwrap();
    host.store
        .agents_sync_apply(&other.store.agents_sync_export("").unwrap())
        .unwrap();
    assert!(!host.store.agent_stopped(&agent.id));
    // a stale stop (an older stamp) doesn't stop it again
    host.store
        .agents_sync_apply(&json!({"governance": [{
            "id": agent.id, "policy": "{}", "updated_at": "2026-01-01T00:00:00Z",
            "stop": "{\"stopped\":true}", "stop_at": "2026-01-01T00:00:00Z",
        }]}))
        .unwrap();
    assert!(!host.store.agent_stopped(&agent.id));
}

/// THE ROSTER AND THE DIGEST ARE THE OWNER'S, UNDER THE VAULT: private
/// reports, the tasks and approvals of a vault-open ask, and how agents are
/// set up show only to the owner with the vault open — never a count of
/// what was left out — and no key but the owner's reaches either (not an
/// agent's, an ordinary one's or an ember's; neither route is in the key
/// table). "Since you last looked" is per viewer.
#[tokio::test]
async fn test_the_roster_and_digest_show_private_items_only_to_the_owner_with_the_vault_open() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let secret = agent_key(&state, &agent);
    let (_, second) = admin(&state, "phone");
    let (admin_id, admin) = admin(&state, "cli");
    let (_, ordinary) = state
        .store
        .create_api_key_scoped(&owner(), "tool", &["read".into()], None, None)
        .unwrap();
    // a run in the open, and one born of a vault-open ask (its report is
    // filed in the vault)
    let finish = |request: &str, sensitive: bool| {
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
        report(&state, &task.id, true, "three lines").unwrap();
        task
    };
    finish("tidy the release notes", false);
    finish("look over the vaulted plan", true);
    // waiting for the owner: one in the open, one of a vault-open ask
    for (request, sensitive) in [
        ("post the changelog", false),
        ("send the vaulted plan", true),
    ] {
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
            .add_approval(
                &task.id,
                "dispatch",
                None,
                &format!("research-agent → {request}"),
                &json!({}),
                "pending",
                None,
            )
            .unwrap();
    }
    let app = crate::http::router(state.clone());

    // no key but the owner's reaches them
    for uri in [
        "/v1/agents/roster",
        "/v1/agents/digest",
        "/v1/agents/digest/seen",
    ] {
        let method = if uri.ends_with("/seen") {
            "POST"
        } else {
            "GET"
        };
        for key in [&secret, &ordinary] {
            let (status, _) = call(&app, method, uri, json!({}), key).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
        }
        assert!(
            crate::http::key_route_scopes(method, uri).is_empty(),
            "{uri} is in the key table"
        );
        assert!(
            !crate::plugins::plugin_route_allowed(uri, method, &["read".to_string()]),
            "an ember reaches {uri}"
        );
    }
    for uri in ["/v1/agents/stop", "/v1/agents/start"] {
        assert!(crate::http::key_route_scopes("POST", uri).is_empty());
    }

    // the owner, vault locked
    let (status, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{roster}");
    assert_eq!(roster["locked"], true);
    let card = &roster["agents"][0];
    assert_eq!(
        card["last_report"]["title"],
        "research-agent: tidy the release notes"
    );
    assert_eq!(card["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(card["queued"].as_array().unwrap().len(), 1);
    for setup in ["charter", "clearance", "envelope", "boards"] {
        assert!(card.get(setup).is_none(), "{setup} shows while locked");
    }
    let (status, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{digest}");
    assert_eq!(digest["moved"].as_array().unwrap().len(), 1);
    assert_eq!(digest["counts"]["moved"], 1, "nothing left out is counted");
    assert_eq!(digest["needs_you"].as_array().unwrap().len(), 1);
    assert_eq!(digest["counts"]["needs_you"], 1);
    for shown in [&roster, &digest] {
        let text = shown.to_string();
        assert!(!text.contains("vaulted"), "{text}");
    }

    // with the vault open
    unlock(&state, &admin_id);
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert_eq!(roster["locked"], false);
    let card = &roster["agents"][0];
    assert!(card["charter"].is_object() && card["clearance"].is_object());
    assert_eq!(card["approvals"].as_array().unwrap().len(), 2);
    // read a second after the runs ended (what lands in the second a digest
    // is read stays news: stamps have whole seconds)
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(digest["moved"].as_array().unwrap().len(), 2);
    assert_eq!(digest["needs_you"].as_array().unwrap().len(), 2);
    assert!(digest.to_string().contains("look over the vaulted plan"));

    // looked: what moved before is no longer news for this viewer — but is
    // for another of the owner's keys, which hasn't looked
    let (status, _) = call(
        &app,
        "POST",
        "/v1/agents/digest/seen",
        json!({"as_of": digest["as_of"]}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, after) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(after["counts"]["moved"], 0, "{after}");
    assert_eq!(after["counts"]["needs_you"], 2, "what waits still waits");
    let (_, theirs) = call(&app, "GET", "/v1/agents/digest", json!({}), &second).await;
    assert_eq!(theirs["counts"]["moved"], 1, "{theirs}");
}

/// Store one memory of the owner's, in `area`; its id.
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

/// A PROPOSAL CARRYING A MEMORY THAT MOVED INTO THE VAULT LEAVES THE LOCKED
/// DIGEST: its target is the agent's words, and the memory they carry is
/// read again as the digest is read — the line is left out, and not
/// counted, for a viewer whose vault is locked; shown again once it opens.
#[tokio::test]
async fn test_a_proposal_carrying_a_memory_moved_into_the_vault_leaves_the_locked_digest() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    let memory = remember(&state, "launch-plan", "work", "the launch plan");
    let mut labels = state
        .store
        .episode_labels(std::slice::from_ref(&memory))
        .unwrap();
    labels.push(hearthloom_core::store::ContentLabel::agent_wrote(
        &agent.id,
        &agent.name,
        &hearthloom_core::store::Clearance::all(),
    ));
    state
        .store
        .board_entry_add(
            &Actor::new(format!("agent:{}", agent.name)),
            &state.home,
            &hearthloom_core::store::NewBoardEntry {
                board_id: board.id.clone(),
                writer: format!("agent:{}", agent.id),
                writer_name: agent.name.clone(),
                kind: "proposal".into(),
                section: None,
                target: Some("the quarterly launch plan".into()),
                body: "post the plan".into(),
                labels,
                status: "live".into(),
                reason: None,
                task_id: None,
            },
        )
        .unwrap();
    let (admin_id, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let proposals = |digest: &Value| {
        digest["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "proposal")
            .count()
    };

    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(proposals(&digest), 1, "{digest}");
    assert_eq!(digest["counts"]["needs_you"], 1);
    // the memory it carries moves into the vault
    state
        .store
        .set_episode_scopes(&owner(), std::slice::from_ref(&memory), "private")
        .unwrap();
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(proposals(&digest), 0, "{digest}");
    assert_eq!(
        digest["counts"]["needs_you"], 0,
        "nothing left out is counted"
    );
    assert!(!digest.to_string().contains("quarterly launch plan"));
    // with the vault open it shows
    unlock(&state, &admin_id);
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(proposals(&digest), 1, "{digest}");
    assert!(digest.to_string().contains("quarterly launch plan"));
}

/// A PROPOSAL CARRYING AN ENTITY MOVED INTO THE VAULT LEAVES THE LOCKED
/// DIGEST: the entity's label is read again as the digest is read, as a
/// memory's is.
#[tokio::test]
async fn test_a_proposal_carrying_an_entity_moved_into_the_vault_leaves_the_locked_digest() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    state
        .store
        .apply_batch(
            &state.home,
            &hearthloom_core::IngestBatch {
                actor: "human:dashboard".into(),
                session_id: None,
                episodes: vec![hearthloom_core::EpisodeDraft {
                    source: "notes".into(),
                    source_ref: "met-ada".into(),
                    kind: "note".into(),
                    title: "met Ada".into(),
                    body: "met Ada Quill about the launch".into(),
                    event_time: hearthloom_core::EventTime::parse_rfc3339(
                        "2026-05-01T09:00:00Z",
                        hearthloom_core::TimeUncertainty::Exact,
                    )
                    .unwrap(),
                    trust: "self".into(),
                    scope: Some("work".into()),
                    entities: vec![hearthloom_core::EntityRef {
                        entity_type: "Person".into(),
                        name: "Ada Quill".into(),
                        role: "about".into(),
                        attributes: vec![],
                    }],
                    edges: vec![],
                }],
            },
        )
        .unwrap();
    state
        .store
        .set_entity_scope(&owner(), "Ada Quill", "work", false)
        .unwrap();
    let ada = state.store.entity_by_name("Ada Quill").unwrap().unwrap().id;
    let mut labels = state.store.entity_labels(&[ada]).unwrap();
    labels.push(hearthloom_core::store::ContentLabel::agent_wrote(
        &agent.id,
        &agent.name,
        &hearthloom_core::store::Clearance::all(),
    ));
    state
        .store
        .board_entry_add(
            &Actor::new(format!("agent:{}", agent.name)),
            &state.home,
            &hearthloom_core::store::NewBoardEntry {
                board_id: board.id.clone(),
                writer: format!("agent:{}", agent.id),
                writer_name: agent.name.clone(),
                kind: "proposal".into(),
                section: None,
                target: Some("the note about Ada".into()),
                body: "post it".into(),
                labels,
                status: "live".into(),
                reason: None,
                task_id: None,
            },
        )
        .unwrap();
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let proposals = |digest: &Value| {
        digest["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "proposal")
            .count()
    };

    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(proposals(&digest), 1, "{digest}");
    // the entity it carries moves into the vault
    state
        .store
        .set_entity_scope(&owner(), "Ada Quill", "private", false)
        .unwrap();
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(proposals(&digest), 0, "{digest}");
    assert_eq!(digest["counts"]["needs_you"], 0);
    assert!(!digest.to_string().contains("the note about Ada"));
}

/// EVERY APPROVAL WAITING IS COUNTED, PAST ANY PAGE: with more approvals
/// waiting than a hundred, the digest counts each the viewer may see — a
/// vault-open ask's only with the vault open — and lists a page; the
/// roster card lists a page of its agent's and counts them all.
#[tokio::test]
async fn test_every_approval_waiting_is_counted() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let other = new_agent(&state, "ops-agent", json!({}));
    let quiet = new_agent(&state, "quiet-agent", json!({}));
    for (of, n, sensitive) in [(&agent, 110, false), (&agent, 5, true), (&other, 3, false)] {
        for i in 0..n {
            let task = state
                .store
                .create_agent_task(
                    &owner(),
                    None,
                    Some(&of.id),
                    &format!("request {i}"),
                    "b",
                    &[],
                    None,
                    sensitive,
                )
                .unwrap();
            state
                .store
                .add_approval(&task.id, "dispatch", None, "s", &json!({}), "pending", None)
                .unwrap();
        }
    }
    let (admin_id, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    for (open, all) in [(false, 110), (true, 115)] {
        if open {
            unlock(&state, &admin_id);
        }
        let digest = look(&app, &admin).await;
        assert_eq!(
            digest["counts"]["needs_you"],
            all + 3,
            "{}",
            digest["counts"]
        );
        let listed = digest["needs_you"].as_array().unwrap().len();
        assert!(listed > 0 && listed < all, "a page is listed: {listed}");
        let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
        let card_of = |a: &AgentRow| -> Value {
            roster["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == json!(a.id))
                .cloned()
                .unwrap()
        };
        let card = card_of(&agent);
        assert_eq!(card["approvals_total"], all, "{card}");
        let on_card = card["approvals"].as_array().unwrap();
        assert!(!on_card.is_empty() && on_card.len() < all);
        assert!(
            open || on_card.iter().all(|a| a["sensitive"] == json!(false)),
            "a vault-open ask's approval shows only with the vault open"
        );
        // each card lists and counts its own agent's, and only those
        assert!(on_card.iter().all(|a| a["agent_id"] == json!(agent.id)));
        let card = card_of(&other);
        assert_eq!(card["approvals_total"], 3, "{card}");
        let on_card = card["approvals"].as_array().unwrap();
        assert_eq!(on_card.len(), 3);
        assert!(on_card.iter().all(|a| a["agent_id"] == json!(other.id)));
        let card = card_of(&quiet);
        assert_eq!(card["approvals_total"], 0, "{card}");
        assert_eq!(card["approvals"], json!([]), "{card}");
    }
}

/// Hold `n` entries on a public board, each carrying a memory that is in
/// the vault; then propose one post carrying nothing private.
fn crowd_a_board(state: &AppState, agent: &AgentRow, n: usize) {
    let board = state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    let secret = remember(state, "vaulted-plan", "private", "the vaulted plan");
    let vaulted = state
        .store
        .episode_labels(std::slice::from_ref(&secret))
        .unwrap();
    let entry = |kind: &str, status: &str, labels: Vec<hearthloom_core::store::ContentLabel>| {
        let mut labels = labels;
        labels.push(hearthloom_core::store::ContentLabel::agent_wrote(
            &agent.id,
            &agent.name,
            &hearthloom_core::store::Clearance::all(),
        ));
        state
            .store
            .board_entry_add(
                &Actor::new(format!("agent:{}", agent.name)),
                &state.home,
                &hearthloom_core::store::NewBoardEntry {
                    board_id: board.id.clone(),
                    writer: format!("agent:{}", agent.id),
                    writer_name: agent.name.clone(),
                    kind: kind.into(),
                    section: None,
                    target: (kind == "proposal").then(|| "the public changelog".to_string()),
                    body: "words".into(),
                    labels,
                    status: status.into(),
                    reason: None,
                    task_id: None,
                },
            )
            .unwrap();
    };
    for _ in 0..n {
        entry("entry", "held", vaulted.clone());
    }
    entry("proposal", "live", Vec::new());
}

/// ENTRIES LEFT OUT NEVER STAND IN FOR THOSE AFTER THEM: with more waiting
/// entries carrying what the vault holds than one read takes, a public
/// proposal after them still shows to a locked viewer, and is counted.
#[tokio::test]
async fn test_hidden_board_entries_never_hide_a_proposal_after_them() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    crowd_a_board(&state, &agent, 1001);
    let (admin_id, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    let kinds: Vec<&str> = digest["needs_you"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["kind"].as_str())
        .collect();
    assert_eq!(kinds, vec!["proposal"], "{}", digest["needs_you"]);
    assert_eq!(
        digest["counts"]["needs_you"], 1,
        "nothing left out is counted"
    );
    // with the vault open, every one is counted, past the first read
    unlock(&state, &admin_id);
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(digest["counts"]["needs_you"], 1002, "{}", digest["counts"]);
}

/// Wait for the start of the next whole second. What moved is stamped as
/// this node sees it move, in whole seconds: what is written right after
/// this lands in a second of its own, and a digest read after it isn't read
/// in the second its items moved in (what moves in the second a digest is
/// read stays news after "I've looked").
async fn next_second() {
    let into = u64::from(chrono::Utc::now().timestamp_subsec_millis());
    tokio::time::sleep(std::time::Duration::from_millis(1000 - into.min(999) + 30)).await;
}

/// A message row as a peer sends it on the messages leg: a thread an agent
/// settled at `at`, its summary filed as `summary`.
pub(super) fn settled_message(agent: &AgentRow, i: usize, at: &str, summary: &str) -> Value {
    json!({
        "id": format!("am_settled{i:03}"), "thread": format!("th_settled{i:03}"),
        "sender": format!("agent:{}", agent.id), "sender_name": agent.name,
        "recipient": "owner", "recipient_name": "you", "body": "done", "labels": [],
        "status": "sent", "settles": true, "summary_episode": summary,
        "sent_at": at, "updated_at": at,
    })
}

/// HIDDEN THINGS NEVER FILL A PAGE OF WHAT MOVED: more threads than a page,
/// settled in one second with their summaries in the vault, then a run in
/// the open — a locked viewer's digest shows the run, and "I've looked"
/// moves past it.
#[tokio::test]
async fn test_a_second_of_hidden_threads_never_hides_a_run_after_it() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let secret = remember(&state, "vaulted-summary", "private", "the vaulted summary");
    let one_second = stamp_ago(chrono::Duration::hours(2));
    let items: Vec<Value> = (0..13)
        .map(|i| settled_message(&agent, i, &one_second, &secret))
        .collect();
    next_second().await;
    assert_eq!(
        state
            .store
            .messages_apply(&json!({ "items": items }))
            .unwrap(),
        13
    );
    next_second().await;
    let later = stamp_ago(chrono::Duration::hours(1));
    state
        .store
        .agents_sync_apply(&json!({
            "tasks": [task_row(&agent, "at_open_run", "done", &later, Some(&later))]
        }))
        .unwrap();
    next_second().await;
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    let moved: Vec<&str> = digest["moved"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["request"].as_str())
        .collect();
    assert_eq!(moved, vec!["request at_open_run"], "{digest}");
    assert_eq!(digest["counts"]["moved"], 1);
    let (status, _) = call(
        &app,
        "POST",
        "/v1/agents/digest/seen",
        json!({"as_of": digest["as_of"]}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, after) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert_eq!(after["counts"]["moved"], 0, "{after}");
}

/// WHAT SYNCS IN AFTER A LOOK IS NEWS, WHATEVER TIME ITS NODE GAVE IT: a run
/// that finished elsewhere and a thread settled elsewhere before the owner
/// last looked here, arriving after that look, are listed and counted — by
/// when this node saw them, showing when they happened — and a later write
/// to them (a peer's newer copy: a read, a note on the task) doesn't bring
/// them back once looked at.
#[tokio::test]
async fn test_what_syncs_in_after_a_look_is_news_whatever_its_time() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let summary = remember(&state, "summary-elsewhere", "work", "settled elsewhere");
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    // the owner looks: nothing moved
    let digest = look(&app, &admin).await;
    assert_eq!(digest["counts"]["moved"], 0, "{digest}");
    looked(&app, &admin, &digest).await;

    // then a run and a thread of two hours ago arrive from another node
    let then = stamp_ago(chrono::Duration::hours(2));
    next_second().await;
    state
        .store
        .agents_sync_apply(&json!({
            "tasks": [task_row(&agent, "at_from_elsewhere", "done", &then, Some(&then))]
        }))
        .unwrap();
    let message = settled_message(&agent, 0, &then, &summary);
    state
        .store
        .messages_apply(&json!({ "items": [message.clone()] }))
        .unwrap();
    next_second().await;
    let digest = look(&app, &admin).await;
    assert_eq!(digest["counts"]["moved"], 2, "{digest}");
    let moved = digest["moved"].as_array().unwrap();
    let lines: Vec<String> = moved.iter().map(moved_line).collect();
    assert!(
        lines.contains(&"request at_from_elsewhere".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"thread settled elsewhere".to_string()),
        "{lines:?}"
    );
    assert!(
        moved.iter().all(|m| m["at"] == json!(then)),
        "each shows when it happened: {moved:?}"
    );
    looked(&app, &admin, &digest).await;

    // later writes to them leave them looked at
    let read = stamp_ago(chrono::Duration::zero());
    let mut copy = message;
    copy["read_at"] = json!(read);
    copy["updated_at"] = json!(read);
    assert_eq!(
        state
            .store
            .messages_apply(&json!({ "items": [copy] }))
            .unwrap(),
        1
    );
    let mut task = task_row(&agent, "at_from_elsewhere", "done", &then, Some(&then));
    task["updated_at"] = json!(read);
    task["result"] = json!("three lines");
    state
        .store
        .agents_sync_apply(&json!({ "tasks": [task] }))
        .unwrap();
    next_second().await;
    let digest = look(&app, &admin).await;
    assert_eq!(digest["counts"]["moved"], 0, "{digest}");
}

/// The owner's digest, through the router.
async fn look(app: &axum::Router, admin: &str) -> Value {
    let (status, digest) = call(app, "GET", "/v1/agents/digest", json!({}), admin).await;
    assert_eq!(status, StatusCode::OK, "{digest}");
    digest
}

/// "I've looked", at the mark that digest gave.
async fn looked(app: &axum::Router, admin: &str, digest: &Value) {
    let (status, _) = call(
        app,
        "POST",
        "/v1/agents/digest/seen",
        json!({"as_of": digest["as_of"]}),
        admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// A thread summary filed under `source_ref` (the source threads are filed
/// in, `coordination`), in the open; its id.
pub(super) fn file_summary(state: &AppState, source_ref: &str, title: &str) -> String {
    state
        .store
        .apply_batch(
            &state.home,
            &hearthloom_core::IngestBatch {
                actor: "human:dashboard".into(),
                session_id: None,
                episodes: vec![hearthloom_core::EpisodeDraft {
                    source: "coordination".into(),
                    source_ref: source_ref.into(),
                    kind: "thread".into(),
                    title: title.into(),
                    body: format!("{title} — the agents' words"),
                    event_time: hearthloom_core::EventTime::parse_rfc3339(
                        "2026-05-01T09:00:00Z",
                        hearthloom_core::TimeUncertainty::Exact,
                    )
                    .unwrap(),
                    trust: "agent".into(),
                    scope: Some("work".into()),
                    entities: vec![],
                    edges: vec![],
                }],
            },
        )
        .unwrap();
    hearthloom_core::ids::episode_id("coordination", source_ref)
}

/// A THREAD FILED AGAIN SHOWS ITS SUMMARY AS IT STANDS: settled twice, its
/// earlier settling message names the first summary — replaced since by
/// the second filing's — and its later one the second. The digest lists
/// the thread with the second summary, and counts it, whichever summary's
/// id sorts first (the thread here is picked so the replaced one's does).
#[tokio::test]
async fn test_a_thread_filed_again_shows_its_standing_summary() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let id = |r: &str| hearthloom_core::ids::episode_id("coordination", r);
    // a thread whose first summary's id is the greater
    let thread = (0..64)
        .map(|i| format!("th_filed{i:02}"))
        .find(|t| id(&format!("thread:{t}")) > id(&format!("thread:{t}#r2")))
        .expect("a thread whose replaced summary's id sorts last");
    let first = file_summary(&state, &format!("thread:{thread}"), "first summary");
    let second = file_summary(&state, &format!("thread:{thread}#r2"), "second summary");
    assert!(first > second);
    let at = stamp_ago(chrono::Duration::hours(1));
    let later = stamp_ago(chrono::Duration::minutes(30));
    let message = |id: &str, at: &str, summary: &str| {
        let mut m = settled_message(&agent, 0, at, summary);
        m["id"] = json!(id);
        m["thread"] = json!(thread);
        m
    };
    state
        .store
        .messages_apply(&json!({ "items": [
            message("am_filed_1", &at, &first),
            message("am_filed_2", &later, &second),
        ] }))
        .unwrap();
    next_second().await;
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    let lines: Vec<String> = digest["moved"]
        .as_array()
        .unwrap()
        .iter()
        .map(moved_line)
        .collect();
    assert_eq!(lines, vec!["thread second summary"], "{digest}");
    assert_eq!(digest["counts"]["moved"], 1, "{digest}");
}

/// One line of what moved, told apart from the rest: a run by its request,
/// a thread by its summary's title.
fn moved_line(item: &Value) -> String {
    match item["kind"].as_str() {
        Some("thread") => format!("thread {}", item["summary"]["title"].as_str().unwrap_or("")),
        _ => item["request"].as_str().unwrap_or("").to_string(),
    }
}

/// A SECOND THAT HOLDS MORE THAN A PAGE COMES A PAGE AT A TIME, HOWEVER MUCH
/// IT HOLDS: one look shows a page of it — its runs, then its threads — and
/// "I've looked" passes only what that page showed, so each next look shows
/// the next part of the second, the count falls by exactly what was shown,
/// a mark sent again from an earlier look moves nothing back, and every
/// run and thread is shown once.
#[tokio::test]
async fn test_a_crowded_second_comes_a_page_at_a_time_and_looking_passes_only_what_was_shown() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let one_second = stamp_ago(chrono::Duration::hours(1));
    let next_second_at = stamp_ago(chrono::Duration::hours(1) - chrono::Duration::seconds(1));
    let tasks: Vec<Value> = (0..30)
        .map(|i| {
            task_row(
                &agent,
                &format!("at_crowd_{i:02}"),
                "done",
                &one_second,
                Some(&one_second),
            )
        })
        .collect();
    let threads: Vec<Value> = (0..9)
        .map(|i| {
            let summary = remember(
                &state,
                &format!("thread-summary-{i}"),
                "work",
                &format!("summary {i}"),
            );
            settled_message(&agent, i, &one_second, &summary)
        })
        .collect();
    // thirty runs and nine threads arrive in one second, a run in the next
    next_second().await;
    state
        .store
        .agents_sync_apply(&json!({ "tasks": tasks }))
        .unwrap();
    assert_eq!(
        state
            .store
            .messages_apply(&json!({ "items": threads }))
            .unwrap(),
        9
    );
    next_second().await;
    state
        .store
        .agents_sync_apply(&json!({ "tasks": [task_row(
            &agent,
            "at_after",
            "done",
            &next_second_at,
            Some(&next_second_at),
        )] }))
        .unwrap();
    next_second().await;
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let mut shown: Vec<String> = Vec::new();
    let mut marks: Vec<Value> = Vec::new();
    loop {
        let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
        let page: Vec<String> = digest["moved"]
            .as_array()
            .unwrap()
            .iter()
            .map(moved_line)
            .collect();
        // every one not yet shown is counted, the rest of a crowded second
        // included
        assert_eq!(
            digest["counts"]["moved"],
            json!(40 - shown.len()),
            "{digest}"
        );
        if page.is_empty() {
            break;
        }
        // a page, however much its second holds
        assert!(page.len() <= 12, "{page:?}");
        shown.extend(page);
        marks.push(digest["as_of"].clone());
        let (status, _) = call(
            &app,
            "POST",
            "/v1/agents/digest/seen",
            json!({"as_of": digest["as_of"]}),
            &admin,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        if marks.len() == 2 {
            // the first look's mark, sent again, moves nothing back
            let (status, _) = call(
                &app,
                "POST",
                "/v1/agents/digest/seen",
                json!({"as_of": marks[0]}),
                &admin,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        assert!(marks.len() < 10, "the pages end: {shown:?}");
    }
    let unique: std::collections::HashSet<&String> = shown.iter().collect();
    assert_eq!(
        unique.len(),
        40,
        "every run and thread was shown: {shown:?}"
    );
    assert_eq!(shown.len(), 40, "and once: {shown:?}");
    // runs of the crowded second first, then its threads, then what came
    // after it
    let first_thread = shown.iter().position(|l| l.starts_with("thread")).unwrap();
    assert_eq!(first_thread, 30, "{shown:?}");
    assert_eq!(shown.last().unwrap(), "request at_after");
    // four looks into the second (12 runs, 12 runs, 6 runs and 6 threads, 3
    // threads), one past it
    assert_eq!(marks.len(), 5, "{marks:?}");
}

/// A LOOK READ IN THE SECOND MORE THAN A PAGE MOVED IN ACKNOWLEDGES NONE OF
/// IT: more than a page of runs finish and a digest is read in one second;
/// then, still in it, a run that started before them — its row older than
/// theirs — finishes. "I've looked" at that digest, sent once the second
/// has ended, passes nothing of it: the digest counts every one of them and
/// its pages show each once, that run included.
#[tokio::test]
async fn test_a_run_finishing_in_the_second_a_digest_is_read_is_still_news() {
    for _attempt in 0..5 {
        let (state, _tmp) = state();
        let agent = new_agent(&state, "research-agent", json!({}));
        let (_, admin) = admin(&state, "cli");
        let app = crate::http::router(state.clone());
        let first = queued_task(&state, &agent, "the first run");
        state
            .store
            .set_agent_task_status(&owner(), &first.id, "running", None, None, None)
            .unwrap();
        let digest = look(&app, &admin).await;
        assert_eq!(digest["counts"]["moved"], 0, "{digest}");
        looked(&app, &admin, &digest).await;

        // one second: thirteen runs finish, a digest is read, the first run
        // finishes
        next_second().await;
        let at = stamp_ago(chrono::Duration::zero());
        let crowd: Vec<Value> = (0..13)
            .map(|i| task_row(&agent, &format!("at_crowd_{i:02}"), "done", &at, Some(&at)))
            .collect();
        state
            .store
            .agents_sync_apply(&json!({ "tasks": crowd }))
            .unwrap();
        let read = look(&app, &admin).await;
        assert!(!read["moved"].as_array().unwrap().is_empty(), "{read}");
        state
            .store
            .set_agent_task_status(&owner(), &first.id, "done", None, None, None)
            .unwrap();
        let runs = state.store.agent_runs_finished("", true, 100).unwrap();
        let seconds: std::collections::HashSet<&str> =
            runs.iter().map(|r| r.moved_at.as_str()).collect();
        if runs.len() != 14 || seconds.len() != 1 {
            // the second ended part way: try again
            continue;
        }

        // "I've looked" at what was read, after that second
        next_second().await;
        looked(&app, &admin, &read).await;
        let mut shown: Vec<String> = Vec::new();
        for _ in 0..5 {
            let digest = look(&app, &admin).await;
            assert_eq!(
                digest["counts"]["moved"],
                json!(14 - shown.len()),
                "{digest}"
            );
            let page: Vec<String> = digest["moved"]
                .as_array()
                .unwrap()
                .iter()
                .map(moved_line)
                .collect();
            if page.is_empty() {
                break;
            }
            shown.extend(page);
            looked(&app, &admin, &digest).await;
        }
        assert!(shown.contains(&"the first run".to_string()), "{shown:?}");
        assert_eq!(shown.len(), 14, "each once: {shown:?}");
        return;
    }
    panic!("no attempt kept its writes and its look within one second");
}

/// A MARK FOR A TIME TO COME ACKNOWLEDGES NOTHING OF THE SECOND IT IS SENT
/// IN: a run that finishes in that second, after it, is still counted and
/// shown.
#[tokio::test]
async fn test_a_mark_for_a_time_to_come_never_passes_the_second_it_is_sent_in() {
    for _attempt in 0..5 {
        let (state, _tmp) = state();
        let agent = new_agent(&state, "research-agent", json!({}));
        let (_, admin) = admin(&state, "cli");
        let app = crate::http::router(state.clone());
        next_second().await;
        let sent_in = stamp_ago(chrono::Duration::zero());
        let (status, _) = call(
            &app,
            "POST",
            "/v1/agents/digest/seen",
            json!({"as_of": "2999-01-01T00:00:00Z"}),
            &admin,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let late = queued_task(&state, &agent, "the late run");
        state
            .store
            .set_agent_task_status(&owner(), &late.id, "done", None, None, None)
            .unwrap();
        let runs = state.store.agent_runs_finished("", true, 10).unwrap();
        if runs.len() != 1 || runs[0].moved_at != sent_in {
            // the second ended part way: try again
            continue;
        }
        next_second().await;
        let digest = look(&app, &admin).await;
        assert_eq!(digest["counts"]["moved"], 1, "{digest}");
        let lines: Vec<String> = digest["moved"]
            .as_array()
            .unwrap()
            .iter()
            .map(moved_line)
            .collect();
        assert_eq!(lines, vec!["the late run"], "{digest}");
        return;
    }
    panic!("no attempt kept its mark and its run within one second");
}

/// A THREAD SETTLED MORE THAN ONCE IS ONE THREAD, AT ITS LATEST SETTLING
/// MESSAGE: beside a second holding more than a page of runs, a thread
/// settled in that second and again in the next, and one settled twice
/// within it — each look's count falls by exactly what the last one showed,
/// and each thread is shown once, the one settled again after the crowded
/// second.
#[tokio::test]
async fn test_a_thread_settled_again_is_counted_and_shown_once() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let one_second = stamp_ago(chrono::Duration::hours(1));
    let next_second_at = stamp_ago(chrono::Duration::hours(1) - chrono::Duration::seconds(1));
    let tasks: Vec<Value> = (0..30)
        .map(|i| {
            task_row(
                &agent,
                &format!("at_crowd_{i:02}"),
                "done",
                &one_second,
                Some(&one_second),
            )
        })
        .collect();
    let again = remember(&state, "summary-again", "work", "settled again");
    let twice = remember(&state, "summary-twice", "work", "settled twice");
    let message = |id: &str, thread: &str, at: &str, summary: &str| {
        let mut m = settled_message(&agent, 0, at, summary);
        m["id"] = json!(id);
        m["thread"] = json!(thread);
        m
    };
    // the runs, both threads' first settling and the second one's second
    // arrive in one second; the first thread is settled again in the next
    next_second().await;
    state
        .store
        .agents_sync_apply(&json!({ "tasks": tasks }))
        .unwrap();
    let items = vec![
        message("am_again_1", "th_again", &one_second, &again),
        message("am_twice_1", "th_twice", &one_second, &twice),
        message("am_twice_2", "th_twice", &one_second, &twice),
    ];
    assert_eq!(
        state
            .store
            .messages_apply(&json!({ "items": items }))
            .unwrap(),
        3
    );
    next_second().await;
    let items = vec![message("am_again_2", "th_again", &next_second_at, &again)];
    assert_eq!(
        state
            .store
            .messages_apply(&json!({ "items": items }))
            .unwrap(),
        1
    );
    next_second().await;
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let mut shown: Vec<String> = Vec::new();
    for _ in 0..10 {
        let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
        assert_eq!(
            digest["counts"]["moved"],
            json!(32 - shown.len()),
            "{shown:?}\n{digest}"
        );
        let page: Vec<String> = digest["moved"]
            .as_array()
            .unwrap()
            .iter()
            .map(moved_line)
            .collect();
        if page.is_empty() {
            break;
        }
        shown.extend(page);
        let (status, _) = call(
            &app,
            "POST",
            "/v1/agents/digest/seen",
            json!({"as_of": digest["as_of"]}),
            &admin,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let unique: std::collections::HashSet<&String> = shown.iter().collect();
    assert_eq!(unique.len(), 32, "{shown:?}");
    assert_eq!(shown.len(), 32, "each once: {shown:?}");
    assert_eq!(shown[30], "thread settled twice", "{shown:?}");
    assert_eq!(shown[31], "thread settled again", "{shown:?}");
}

/// WHAT A NODE SAYS OF ITS AGENTS' ENVELOPES IS HOW AGENTS ARE SET UP: the
/// node list (`GET /v1/nodes`) leaves it out while the owner's vault is
/// locked, as the roster does, and shows it once it is open.
#[tokio::test]
async fn test_the_node_list_shows_envelopes_only_with_the_vault_open() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    set_envelope(&state, &agent, json!({"network": "none", "sandbox": true}));
    supervision::refresh_envelopes(&state);
    let (admin_id, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());
    let mine = |view: &Value| {
        let this = view["this"].clone();
        view["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["node_id"] == this)
            .cloned()
            .unwrap()
    };

    let (status, view) = call(&app, "GET", "/v1/nodes", json!({}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let node = mine(&view);
    assert!(node["roles"].is_object(), "{node}");
    assert!(node["roles"].get("agent_envelopes").is_none(), "{node}");
    assert!(!view.to_string().contains(&agent.id), "{view}");

    unlock(&state, &admin_id);
    let (_, view) = call(&app, "GET", "/v1/nodes", json!({}), &admin).await;
    let node = mine(&view);
    assert_eq!(
        node["roles"]["agent_envelopes"][&agent.id]["network"], "none",
        "{node}"
    );
}

/// A STOP HEARD BY SYNC PAUSES THE ORDERS ONLY ITS HOST HOLDS: an order
/// made on the host that the stopping node never held is paused there, so
/// starting the agent again leaves it off until the owner resumes it.
#[tokio::test]
async fn test_a_stop_heard_by_sync_pauses_orders_only_its_host_holds() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let other = state_at(&tmp.path().join("other"));
    let agent = new_agent(&host, "research-agent", json!({}));
    sync(&host, &other);
    // made on the host after the last sync: the other node never held it
    let order = host
        .store
        .order_create(&owner(), &order_in(&host, &agent, daily(), None))
        .unwrap();
    assert!(other.store.order(&order.id).unwrap().is_none());

    let there = supervision::find(&other, "research-agent").unwrap();
    let stopped = supervision::stop(&other, &there, "", &owner()).unwrap();
    assert_eq!(stopped.orders_paused, 0, "the other node holds none");
    host.store
        .agents_sync_apply(&other.store.agents_sync_export("").unwrap())
        .unwrap();
    supervision::enforce(&host);
    assert!(
        !host.store.order(&order.id).unwrap().unwrap().enabled,
        "the host paused it"
    );
    // started again: the order stays off until the owner resumes it
    supervision::start(&other, &there, &owner()).unwrap();
    host.store
        .agents_sync_apply(&other.store.agents_sync_export("").unwrap())
        .unwrap();
    assert!(!host.store.agent_stopped(&agent.id));
    supervision::enforce(&host);
    assert!(!host.store.order(&order.id).unwrap().unwrap().enabled);
}

/// A STOP TAKES BACK THE HOST'S CALLBACK TOKENS EVEN WHEN THE CANCELLED TASK
/// ARRIVES WITH IT: stopped on a node that held the running task, the stop
/// and that node's cancelled copy of the task reach the host on one page of
/// the agents leg — nothing is left open there to end — and the token the
/// host issued for the run (a dispatched OpenClaw turn keeps one) is taken
/// back on the host's next tick all the same.
#[tokio::test]
async fn test_a_stop_synced_with_its_cancelled_task_still_takes_back_the_hosts_token() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let other = state_at(&tmp.path().join("other"));
    let agent = new_agent(&host, "research-agent", json!({}));
    let running = host
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    host.store
        .start_agent_task_run(&owner(), &running.id, "openclaw", None, None)
        .unwrap();
    // the other node holds the running task too, and stops the agent (a
    // later second: task rows are last-writer-wins by whole-second stamps)
    sync(&host, &other);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let there = supervision::find(&other, "research-agent").unwrap();
    let stopped = supervision::stop(&other, &there, "", &owner()).unwrap();
    assert_eq!(stopped.running, vec![running.id.clone()]);
    // the token the host issued for the run (issued here, after the other
    // node's stop: the two nodes share this test's process, and its token
    // map, which the stop there takes its own tokens back from)
    let token = issue_token(&running.id);
    // one page brings the stop and the cancelled copy: nothing open is left
    host.store
        .agents_sync_apply(&other.store.agents_sync_export("").unwrap())
        .unwrap();
    assert_eq!(status_of(&host, &running.id), "cancelled");
    assert_eq!(task_for_token(&token).as_deref(), Some(running.id.as_str()));
    supervision::enforce(&host);
    assert!(
        task_for_token(&token).is_none(),
        "the run's token outlived the stop"
    );
}

/// THE RUNNER NEVER WAITS ON THE ENVELOPE REFRESH: with the heartbeat due
/// and the reads of the agents' folder settings held up, a turn of the
/// runner still ends a stop heard by sync at once; the refresh runs in the
/// background and publishes what it read once it is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_a_slow_envelope_refresh_never_holds_up_a_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let agent = new_agent(&host, "research-agent", json!({}));
    let queued = queued_task(&host, &agent, "next");
    // a stop heard by sync (another node's row): nothing ended here yet
    let later = (chrono::Utc::now() + chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    host.store
        .agents_sync_apply(&json!({"governance": [{
            "id": agent.id, "policy": "{}", "updated_at": later,
            "stop": "{\"stopped\":true,\"why\":\"\",\"by\":\"human:dashboard\"}",
            "stop_at": later,
        }]}))
        .unwrap();
    assert!(host.store.agent_stopped(&agent.id));
    assert_eq!(status_of(&host, &queued.id), "queued");

    let home = host.home.root().to_path_buf();
    supervision::HOLD_REFRESH.lock().unwrap().push(home.clone());
    let mut announced = std::time::Instant::now()
        .checked_sub(HEARTBEAT)
        .unwrap_or_else(std::time::Instant::now);
    let started = std::time::Instant::now();
    runner_turn(&host, &mut announced);
    let took = started.elapsed();
    let ended = status_of(&host, &queued.id);
    supervision::HOLD_REFRESH
        .lock()
        .unwrap()
        .retain(|h| h != &home);
    assert!(
        took < std::time::Duration::from_secs(2),
        "the turn waited {took:?} on the envelope refresh"
    );
    assert_eq!(ended, "cancelled", "the stop was enforced on that turn");
    // the refresh still runs, in the background, and is published
    let mut published = false;
    for _ in 0..100 {
        if supervision::published_envelopes(&host)
            .get(&agent.id)
            .is_some()
        {
            published = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(published, "the refresh ran once released");
}

/// A MOVE CARRIES THE STOP: an agent stopped where it lives and moved before
/// the stop reached the node it goes to lands there stopped — a key bound to
/// it refused at the door, a task queued for it there cancelled as it would
/// start, a task handed to it refused — and a start the owner made after the
/// move began still wins over the stop the bundle carries.
#[tokio::test]
async fn test_a_move_carries_the_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (
        state_at(&tmp.path().join("a")),
        state_at(&tmp.path().join("b")),
    );
    publish_self(&a);
    publish_self(&b);
    let agent = new_agent(&a, "research-agent", json!({}));
    clear_for_all(&a, &agent);
    let queued = queued_task(&a, &agent, "waiting for its turn");
    sync(&a, &b);
    supervision::stop(&a, &agent, "", &owner()).unwrap();
    assert!(!b.store.agent_stopped(&agent.id), "b hasn't heard of it");

    // moved before any sync: it lands stopped
    let bundle = packed(&a, &agent).unwrap();
    let installed = unpack(&b, &bundle).unwrap();
    assert!(b.store.agent_stopped(&agent.id), "it lands stopped");
    let secret = agent_key(&b, &installed);
    let app = crate::http::router(b.clone());
    let (status, _) = call(&app, "POST", "/mcp", mcp_list(), &secret).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "its key is refused there");
    assert_eq!(status_of(&b, &queued.id), "queued");
    assert!(matches!(
        b.store
            .start_agent_task(
                &owner(),
                &queued.id,
                &node_id(&b),
                "b",
                false,
                "claude_code"
            )
            .unwrap(),
        hearthloom_core::store::TaskStart::Cancelled(_)
    ));
    let handed = b
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    dispatch(&b, &owner(), &installed, &handed, false).unwrap();
    assert_eq!(status_of(&b, &handed.id), "refused");

    // a second agent: stopped, packed, then started by the owner before it
    // lands — the start reaches b first, and the bundle's older stop loses
    let other = new_agent(&a, "writer-agent", json!({}));
    sync(&a, &b);
    supervision::stop(&a, &other, "", &owner()).unwrap();
    let bundle = packed(&a, &other).unwrap();
    supervision::start(&a, &other, &owner()).unwrap();
    b.store
        .agents_sync_apply(&a.store.agents_sync_export("").unwrap())
        .unwrap();
    assert!(!b.store.agent_stopped(&other.id));
    unpack(&b, &bundle).unwrap();
    assert!(
        !b.store.agent_stopped(&other.id),
        "the start made since wins"
    );
}

/// A task row as an older node sends it on the agents leg.
fn task_row(agent: &AgentRow, id: &str, status: &str, at: &str, finished: Option<&str>) -> Value {
    json!({
        "id": id, "agent_id": agent.id, "request": format!("request {id}"), "brief": "b",
        "classes": "[]", "sensitive": 0, "status": status, "actions": 0,
        "created_at": at, "updated_at": at, "started_at": at, "finished_at": finished,
    })
}

fn stamp_ago(d: chrono::Duration) -> String {
    (chrono::Utc::now() - d).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// A BACKLOG NEVER HIDES WHAT RUNS: with one running task older than more
/// than five hundred waiting ones, the card still shows it running, lists a
/// page of the waiting ones and counts them all, and the digest still
/// finds the run past its time limit.
#[tokio::test]
async fn test_a_backlog_never_hides_a_running_task() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let long_ago = stamp_ago(chrono::Duration::hours(3));
    let mut tasks = vec![task_row(&agent, "at_long_run", "running", &long_ago, None)];
    for i in 0..520 {
        let at = stamp_ago(chrono::Duration::minutes(100) - chrono::Duration::seconds(i));
        tasks.push(task_row(
            &agent,
            &format!("at_wait_{i:03}"),
            "proposed",
            &at,
            None,
        ));
    }
    state
        .store
        .agents_sync_apply(&json!({ "tasks": tasks }))
        .unwrap();
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    let card = &roster["agents"][0];
    let running: Vec<&str> = card["running"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(running, vec!["at_long_run"], "{card}");
    assert_eq!(card["queued_total"], 520);
    assert!(card["queued"].as_array().unwrap().len() < 520);
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    assert!(
        digest["stuck"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["task"] == "at_long_run" && i["kind"] == "overdue"),
        "{}",
        digest["stuck"]
    );
}

/// "PAST ITS LIMIT" IS EACH RUN'S OWN LIMIT: a procedure's run is held to
/// the longest a procedure can run, never its agent's limit; a run of an
/// agent hosted on another node to the limit that node says it holds —
/// never a default in their place.
#[tokio::test]
async fn test_the_digest_holds_each_run_to_its_own_time_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let here = state_at(&tmp.path().join("here"));
    // an agent of two hours' limit, hosted on the other node
    let slow = new_agent(&host, "slow-agent", json!({"timeout_secs": 7200}));
    publish_self(&host);
    sync(&host, &here);
    // an agent of the default limit (thirty minutes), hosted here
    let keeper = new_agent(&here, "keeper", json!({}));
    let ago = |mins: i64| stamp_ago(chrono::Duration::minutes(mins));
    let procedure_run = |id: &str, mins: i64| {
        let mut row = task_row(&keeper, id, "running", &ago(mins), None);
        row["preset"] = json!(hearthloom_core::store::PRESET_PROCEDURE);
        row
    };
    here.store
        .agents_sync_apply(&json!({"tasks": [
            procedure_run("at_procedure_45", 45),
            procedure_run("at_procedure_90", 90),
            task_row(&keeper, "at_keeper_45", "running", &ago(45), None),
            task_row(&slow, "at_slow_60", "running", &ago(60), None),
            task_row(&slow, "at_slow_150", "running", &ago(150), None),
        ]}))
        .unwrap();
    let (_, admin) = admin(&here, "cli");
    let app = crate::http::router(here.clone());
    let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
    let overdue: std::collections::HashMap<String, String> = digest["stuck"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "overdue")
        .map(|i| {
            (
                i["task"].as_str().unwrap().to_string(),
                i["why"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let longest = procedure::LONGEST_RUN_SECS / 60;
    assert!(!overdue.contains_key("at_procedure_45"), "{overdue:?}");
    assert!(
        overdue["at_procedure_90"].contains(&format!("past its {longest}-minute limit")),
        "{overdue:?}"
    );
    assert!(
        overdue["at_keeper_45"].contains("past its 30-minute limit"),
        "{overdue:?}"
    );
    assert!(!overdue.contains_key("at_slow_60"), "{overdue:?}");
    assert!(
        overdue["at_slow_150"].contains("past its 120-minute limit"),
        "{overdue:?}"
    );
}

/// THE DIGEST COUNTS EVERYTHING THAT MOVED, AND LOOKING NEVER SKIPS A PAGE:
/// with more runs than a page, the count is all of them, a page shows the
/// oldest, and "I've looked" acknowledges only that page — each next look
/// shows the next, until every run was shown once. A page splits a second
/// only when it holds more than a page.
#[tokio::test]
async fn test_the_digest_counts_everything_and_looking_never_skips_a_page() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "research-agent", json!({}));
    let at = stamp_ago(chrono::Duration::hours(2));
    let runs = |prefix: &str, n: usize| -> Value {
        let tasks: Vec<Value> = (0..n)
            .map(|i| {
                task_row(
                    &agent,
                    &format!("at_{prefix}_{i:02}"),
                    "done",
                    &at,
                    Some(&at),
                )
            })
            .collect();
        json!({ "tasks": tasks })
    };
    // runs arriving in four seconds: five, five, twenty (more than a page)
    // and five
    for batch in [
        runs("run_a", 5),
        runs("run_b", 5),
        runs("burst", 20),
        runs("run_c", 5),
    ] {
        next_second().await;
        state.store.agents_sync_apply(&batch).unwrap();
    }
    next_second().await;
    let (_, admin) = admin(&state, "cli");
    let app = crate::http::router(state.clone());

    let mut shown: Vec<String> = Vec::new();
    let mut looks = 0;
    loop {
        let (_, digest) = call(&app, "GET", "/v1/agents/digest", json!({}), &admin).await;
        let page: Vec<String> = digest["moved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["request"].as_str().unwrap().to_string())
            .collect();
        // every run not yet acknowledged is counted, listed or not
        let seen: std::collections::HashSet<&String> = shown.iter().collect();
        assert_eq!(
            digest["counts"]["moved"],
            json!(35 - seen.len()),
            "{digest}"
        );
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 12, "a page: {page:?}");
        // the runs a second apart are never split from their second; the
        // twenty in one second come as a page and the rest of it
        let burst = page.iter().filter(|r| r.contains("burst")).count();
        assert!(
            burst == 0 || burst == page.len(),
            "the burst's second alone on its pages: {page:?}"
        );
        shown.extend(page);
        let (status, _) = call(
            &app,
            "POST",
            "/v1/agents/digest/seen",
            json!({"as_of": digest["as_of"]}),
            &admin,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        looks += 1;
        assert!(looks < 20, "the pages end");
    }
    let unique: std::collections::HashSet<&String> = shown.iter().collect();
    assert_eq!(unique.len(), 35, "every run was shown: {shown:?}");
    assert_eq!(shown.len(), 35, "and once");
    // the first two seconds on one page, the crowded one on two, the last
    assert_eq!(looks, 4, "{shown:?}");
}

/// AN AGENT HOSTED ELSEWHERE SHOWS ITS ENVELOPE AS ITS HOST LAST SAID: the
/// host reads it (network, held there or not) and publishes it in the
/// synced node list; another node's roster shows it with when it was said —
/// or says the host hasn't said.
#[tokio::test]
async fn test_an_agent_hosted_elsewhere_shows_its_envelope_as_its_host_said() {
    let tmp = tempfile::tempdir().unwrap();
    let host = state_at(&tmp.path().join("host"));
    let other = state_at(&tmp.path().join("other"));
    let agent = new_agent(&host, "research-agent", json!({}));
    set_envelope(&host, &agent, json!({"network": "none", "sandbox": true}));
    publish_self(&host);
    publish_self(&other);
    sync(&host, &other);
    let (admin_id, admin) = admin(&other, "cli");
    unlock(&other, &admin_id);
    let app = crate::http::router(other.clone());
    let card = |roster: &Value| roster["agents"][0].clone();

    // the host hasn't said yet: the card says so
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    let envelope = card(&roster)["envelope"].clone();
    assert_eq!(envelope["unknown"], true, "{envelope}");
    assert!(envelope["why"].as_str().unwrap().contains("hasn't said"));

    // the host reads it and publishes it (a later second: the node list
    // is last-writer-wins by whole-second stamps); the node list carries it
    supervision::refresh_envelopes(&host);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    publish_self(&host);
    sync(&host, &other);
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    let envelope = card(&roster)["envelope"].clone();
    assert_eq!(envelope["network"], "none", "{envelope}");
    assert!(envelope["enforced"].is_boolean());
    assert!(envelope["as_of"].is_string());
    assert_eq!(envelope["from_host"], json!(node_name(&host)));
    // what it says is no more than that: no hosts, paths or secrets
    let said = &supervision::published_envelopes(&host)[&agent.id];
    let keys: Vec<&String> = said.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 4, "{said}");
}

/// AN AGENT'S MONTH ON ITS CARD, AS ITS BUDGET COUNTS IT: this month's runs
/// by how they ended (ok, failed, cancelled — a stop's among them —,
/// refused), the share the owner was asked about, and its spend — priced
/// runs at their price, a subscription run at what the same tokens cost
/// through the API, labelled an estimate — counted from the record alone: a
/// hand-built month, the month before it (which counts for nothing, nor does
/// a run's spend recorded then though it ended now), and another agent's
/// runs (which count for it alone). Shown only with the viewer's vault open
/// and to no key but the owner's, in `agents roster --json` as on the card;
/// and the budget's alert counts the very same spend.
#[tokio::test]
async fn test_the_roster_counts_an_agents_month_as_its_budget_does() {
    use chrono::{Datelike, TimeZone};
    let (state, _tmp) = state();
    let agent = new_agent(&state, "counted-agent", json!({}));
    let other = new_agent(&state, "other-agent", json!({}));
    let theirs = agent_key(&state, &agent);
    let (admin_id, admin) = admin(&state, "cli");
    let now = chrono::Utc::now();
    let month_start = chrono::Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .unwrap();
    let stamp =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // this month, seconds after it began; the month before, days before
    let this = |secs: i64| stamp(month_start + chrono::Duration::seconds(secs));
    let last = |days: i64| stamp(month_start - chrono::Duration::days(days));
    let db = rusqlite::Connection::open(state.home.db_path()).unwrap();
    let task = |id: &str, of: &AgentRow, status: &str, error: Option<&str>, ended: Option<&str>| {
        let at = ended.map_or_else(|| this(1), String::from);
        db.execute(
            "INSERT INTO agent_tasks (id, agent_id, request, brief, status, error, created_at,
                                      updated_at, started_at, finished_at)
             VALUES (?1, ?2, 'r', 'b', ?3, ?4, ?5, ?5, ?5, ?6)",
            rusqlite::params![id, of.id, status, error, at, ended],
        )
        .unwrap();
    };
    // tokens of one model, a tenth of a million input tokens at a time
    // (Opus input is $5 a million: each tenth is $0.50)
    let spent = |id: &str, task: &str, model: &str, tenths: i64, at: &str| {
        db.execute(
            "INSERT INTO llm_usage (id, ts, node, purpose, ref_id, provider, model, tier,
                                    input_tokens, output_tokens, cache_creation_tokens,
                                    cache_read_tokens, latency_ms, status)
             VALUES (?1, ?2, 'local', 'agent', ?3, 'claude-code', ?4, 'agent', ?5, 0, 0, 0, 1,
                     'ok')",
            rusqlite::params![id, at, task, model, tenths * 100_000],
        )
        .unwrap();
    };
    let approval = |id: &str, task: &str, kind: &str, status: &str, by: Option<&str>| {
        db.execute(
            "INSERT INTO agent_approvals (id, task_id, kind, summary, status, decided_by,
                                          created_at, updated_at)
             VALUES (?1, ?2, ?3, 's', ?4, ?5, ?6, ?6)",
            rusqlite::params![id, task, kind, status, by, this(2)],
        )
        .unwrap();
    };
    let (opus, subscription) = ("claude-opus-4-8", "subscription:claude-opus-4-8");
    let governance = hearthloom_core::store::GOVERNANCE_DECIDER;
    // a priced run, done: it went by itself ($10)
    task("at_priced", &agent, "done", None, Some(&this(10)));
    spent("lu_priced", "at_priced", opus, 20, &this(5));
    approval(
        "ap_priced",
        "at_priced",
        "dispatch",
        "auto",
        Some(governance),
    );
    // a run on a subscription, done: the owner let it start ($5, estimated)
    task("at_sub", &agent, "done", None, Some(&this(11)));
    spent("lu_sub", "at_sub", subscription, 10, &this(6));
    approval(
        "ap_sub",
        "at_sub",
        "dispatch",
        "approved",
        Some("human:dashboard"),
    );
    // failed ($2): an action put to the owner, never answered
    task(
        "at_failed",
        &agent,
        "failed",
        Some("it broke"),
        Some(&this(12)),
    );
    spent("lu_failed", "at_failed", opus, 4, &this(7));
    approval(
        "ap_failed",
        "at_failed",
        "tool",
        "denied",
        Some("system:timeout"),
    );
    // declined by the owner before it started
    task(
        "at_declined",
        &agent,
        "cancelled",
        Some("you declined it"),
        Some(&this(13)),
    );
    approval(
        "ap_declined",
        "at_declined",
        "dispatch",
        "denied",
        Some("key:cli"),
    );
    // ended by its stop; and one its policy refused
    task(
        "at_stopped",
        &agent,
        "cancelled",
        Some(STOPPED_WHY),
        Some(&this(14)),
    );
    approval(
        "ap_stopped",
        "at_stopped",
        "dispatch",
        "auto",
        Some(governance),
    );
    task(
        "at_refused",
        &agent,
        "refused",
        Some("never"),
        Some(&this(15)),
    );
    approval(
        "ap_refused",
        "at_refused",
        "dispatch",
        "denied",
        Some(governance),
    );
    // still running ($1): its spend counts, it isn't a run that ended
    task("at_running", &agent, "running", None, None);
    spent("lu_running", "at_running", opus, 2, &this(8));
    // ended now, spent last month: a run, but no spend this month
    task("at_span", &agent, "done", None, Some(&this(16)));
    spent("lu_span", "at_span", opus, 10, &last(1));
    // the month before: nothing of it counts
    task("at_old", &agent, "done", None, Some(&last(3)));
    spent("lu_old", "at_old", opus, 40, &last(3));
    approval(
        "ap_old",
        "at_old",
        "dispatch",
        "approved",
        Some("human:dashboard"),
    );
    task(
        "at_old_failed",
        &agent,
        "failed",
        Some("it broke"),
        Some(&last(2)),
    );
    // another agent's month counts for it alone ($50)
    task("ot_done", &other, "done", None, Some(&this(17)));
    spent("lu_other", "ot_done", opus, 100, &this(9));
    approval(
        "ap_other",
        "ot_done",
        "dispatch",
        "approved",
        Some("human:dashboard"),
    );
    drop(db);

    let app = crate::http::router(state.clone());
    let card_of = |roster: &Value, name: &str| -> Value {
        roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .cloned()
            .unwrap()
    };
    // no key but the owner's, and not while the vault is locked
    let (status, _) = call(&app, "GET", "/v1/agents/roster", json!({}), &theirs).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert!(
        card_of(&roster, "counted-agent").get("month").is_none(),
        "the month shows only with the vault open"
    );

    unlock(&state, &admin_id);
    let (status, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{roster}");
    let month = card_of(&roster, "counted-agent")["month"].clone();
    assert_eq!(month["month"], json!(now.format("%Y-%m").to_string()));
    for (key, want) in [
        ("runs", 7),
        ("ok", 3),
        ("failed", 1),
        ("cancelled", 2),
        ("stopped", 1),
        ("refused", 1),
        ("needed_approval", 3),
    ] {
        assert_eq!(month[key], json!(want), "{key}: {month}");
    }
    assert_eq!(month["approval_share"], json!(0.43), "3 of 7");
    assert_eq!(
        month["spend"],
        json!({"total_usd": 18.0, "priced_usd": 13.0, "subscription_estimate_usd": 5.0}),
        "priced $10 + $2 + $1 (still running); the subscription run's $5 an estimate"
    );
    let theirs_month = card_of(&roster, "other-agent")["month"].clone();
    assert_eq!(theirs_month["runs"], 1);
    assert_eq!(theirs_month["needed_approval"], 1);
    assert_eq!(theirs_month["spend"]["total_usd"], json!(50.0));

    // THE ONE FUNCTION: the charter's spend on the card and the budget's
    // alert count exactly what the month shows — at $18 of $20 its 80%
    // alert is raised, for this agent alone
    let charter = state
        .store
        .agent_charter(&agent.id)
        .unwrap()
        .merged(&json!({"budget_usd": 20.0}))
        .unwrap();
    state
        .store
        .agent_charter_set(&owner(), &agent.id, &charter)
        .unwrap();
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    let card = card_of(&roster, "counted-agent");
    assert_eq!(
        card["charter"]["spent_usd"],
        card["month"]["spend"]["total_usd"]
    );
    assert_eq!(
        card["charter"]["spent_subscription_usd"],
        card["month"]["spend"]["subscription_estimate_usd"]
    );
    assert_eq!(
        crate::budget::check_agents(&state).unwrap(),
        vec![(agent.id.clone(), 80)]
    );
}

/// An agent's run that ended at `at`, with what it spent on Opus then
/// (tenths of a million input tokens: $0.50 each), its ledger row `lu_<id>`.
fn ran_and_spent(state: &AppState, agent: &AgentRow, id: &str, at: &str, tenths: i64) {
    let db = rusqlite::Connection::open(state.home.db_path()).unwrap();
    db.execute(
        "INSERT INTO agent_tasks (id, agent_id, request, brief, status, created_at, updated_at,
                                  started_at, finished_at)
         VALUES (?1, ?2, 'r', 'b', 'done', ?3, ?3, ?3, ?3)",
        rusqlite::params![id, agent.id, at],
    )
    .unwrap();
    db.execute(
        "INSERT INTO llm_usage (id, ts, node, purpose, ref_id, provider, model, tier,
                                input_tokens, output_tokens, cache_creation_tokens,
                                cache_read_tokens, latency_ms, status)
         VALUES (?1, ?2, 'local', 'agent', ?3, 'claude-code', 'claude-opus-4-8', 'agent', ?4,
                 0, 0, 0, 1, 'ok')",
        rusqlite::params![format!("lu_{id}"), at, id, tenths * 100_000],
    )
    .unwrap();
}

fn set_budget(state: &AppState, agent: &AgentRow, usd: f64) {
    let charter = state
        .store
        .agent_charter(&agent.id)
        .unwrap()
        .merged(&json!({"budget_usd": usd}))
        .unwrap();
    state
        .store
        .agent_charter_set(&owner(), &agent.id, &charter)
        .unwrap();
}

/// ONE AGENT'S MONTH THAT CAN'T BE READ FAILS ONLY ITS OWN CARD: the roster
/// still comes back with every card (and its Stop button); that agent's month
/// says it is unavailable — on the card and in `agents roster --json` alike —
/// never zeros, and its budget line names no spend; every other agent's month
/// is counted as ever.
#[tokio::test]
async fn test_a_month_that_cant_be_read_fails_only_its_own_card() {
    let (state, _tmp) = state();
    let broken = new_agent(&state, "broken-agent", json!({}));
    let fine = new_agent(&state, "fine-agent", json!({}));
    let (admin_id, admin) = admin(&state, "cli");
    set_budget(&state, &broken, 20.0);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    ran_and_spent(&state, &fine, "at_fine", &now, 4);
    ran_and_spent(&state, &broken, "at_broken", &now, 4);
    // a ledger row of the broken agent's run that doesn't read: its model
    // stored as bytes, not text
    rusqlite::Connection::open(state.home.db_path())
        .unwrap()
        .execute(
            "UPDATE llm_usage SET model = X'00ff' WHERE ref_id = 'at_broken'",
            [],
        )
        .unwrap();
    unlock(&state, &admin_id);
    let app = crate::http::router(state.clone());
    let (status, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{roster}");
    let card_of = |name: &str| -> Value {
        roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no card for {name}: {roster}"))
    };
    let card = card_of("broken-agent");
    assert_eq!(
        card["month"],
        json!({"month": chrono::Utc::now().format("%Y-%m").to_string(),
               "unavailable": supervision::MONTH_UNAVAILABLE}),
        "{card}"
    );
    assert!(card["charter"]["spent_usd"].is_null(), "{card}");
    assert!(card.get("stopped").is_some() && card["id"] == json!(broken.id));
    let month = &card_of("fine-agent")["month"];
    assert_eq!(month["runs"], 1, "{month}");
    assert_eq!(month["spend"]["total_usd"], json!(2.0), "{month}");
}

/// A CARD COUNTS ONE MONTH: the charter's budget line and the month's spend
/// come from one read, for the month the roster was built in — never the
/// budget line for "now" beside the month for another day (a roster built
/// across midnight on the 1st showed last month's on one, this month's on
/// the other).
#[tokio::test]
async fn test_a_cards_budget_line_and_month_count_the_same_month() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "counted-agent", json!({}));
    let (admin_id, _) = admin(&state, "cli");
    set_budget(&state, &agent, 100.0);
    // $1 in January 2025; $5 now
    ran_and_spent(&state, &agent, "at_then", "2025-01-15T00:00:00Z", 2);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    ran_and_spent(&state, &agent, "at_now", &now, 10);
    let _me = hearthloom_core::store::enter_viewer(&format!("key:{admin_id}"));
    state.store.vault_unlock(5);
    let day = chrono::NaiveDate::from_ymd_opt(2025, 1, 31).unwrap();
    let roster = supervision::roster_on(&state, day).unwrap();
    let card = roster["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "counted-agent")
        .cloned()
        .unwrap();
    assert_eq!(card["month"]["month"], "2025-01", "{card}");
    assert_eq!(card["month"]["spend"]["total_usd"], json!(1.0), "{card}");
    assert_eq!(
        card["charter"]["spent_usd"], card["month"]["spend"]["total_usd"],
        "the budget line counts the card's month: {card}"
    );
}

/// A RUN WHOSE ONLY ASK WAS A WRITE HELD FOR THE OWNER is one the owner was
/// asked about: its messages and its board entry go through the agent's own
/// MCP tools and are held (the policy asks), and the run counts in its
/// month's share — still once the owner has sent one message, declined the
/// other and approved the entry. A run that put nothing to the owner
/// doesn't.
#[tokio::test]
async fn test_a_run_whose_writes_were_held_counts_as_asking_the_owner() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "held-agent", json!({}));
    state
        .store
        .create_board(&owner(), &state.home, "launch", "", "", "area:work", "")
        .unwrap();
    let clearance = hearthloom_core::store::Clearance::check(&json!({
        "memory": "compartments", "compartments": ["area:work"],
        "talk": ["owner"], "boards": ["launch"],
    }))
    .unwrap();
    super::clearance::set_clearance(&state, &agent.id, &clearance, &owner()).unwrap();
    let key = agent_key(&state, &agent);
    let app = crate::http::router(state.clone());
    let tool = |name: &str, args: Value| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": name, "arguments": args}})
    };
    let written = |body: &Value| -> Value {
        serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let run = |request: &str| {
        let task = state
            .store
            .create_agent_task(
                &owner(),
                None,
                Some(&agent.id),
                request,
                "Brief.",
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
    };
    let end = |task: &str, status: &str| {
        state
            .store
            .set_agent_task_status(&owner(), task, status, None, None, None)
            .unwrap();
    };

    // a run that sends the owner two messages, both held
    let messaging = run("report to the owner");
    let mut held = Vec::new();
    for text in ["the launch slips", "the launch is on"] {
        let (status, body) = call(
            &app,
            "POST",
            "/mcp",
            tool("send", json!({"to": "owner", "text": text})),
            &key,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let sent = written(&body);
        assert_eq!(sent["status"], "held", "{sent}");
        held.push(sent["id"].as_str().unwrap().to_string());
    }
    end(&messaging, "done");
    // a run that writes a section on the board, held
    let writing = run("write the plan");
    let (_, body) = call(
        &app,
        "POST",
        "/mcp",
        tool(
            "board",
            json!({"board": "launch", "mode": "update_section", "section": "plan",
                   "text": "ship on Friday"}),
        ),
        &key,
    )
    .await;
    let entry = written(&body);
    assert_eq!(entry["status"], "held", "{entry}");
    end(&writing, "failed");
    // a run that put nothing to the owner
    let quiet = run("look around");
    end(&quiet, "done");

    let today = chrono::Utc::now().date_naive();
    let counted = |what: &str| {
        let month = supervision::month(&state, &agent.id, today).unwrap();
        assert_eq!(month["runs"], 3, "{what}: {month}");
        assert_eq!(month["needed_approval"], 2, "{what}: {month}");
        assert_eq!(month["approval_share"], json!(0.67), "{what}: {month}");
    };
    counted("while they wait");
    // the owner decides each: the runs were still put to the owner
    super::coordination::decide_held(&state, &held[0], true).unwrap();
    super::coordination::decide_held(&state, &held[1], false).unwrap();
    state
        .store
        .board_entry_decide(
            &owner(),
            &state.home,
            entry["id"].as_str().unwrap(),
            "approve",
        )
        .unwrap();
    counted("once decided");
}

/// A HELD WRITE IS COUNTED WHEREVER IT LANDS, AND NEVER SHOWN AS WRITTEN: a
/// run whose log of what it wrote is full (200 entries) still counts its held
/// message as one put to the owner; and a held write never joins the run's
/// `outputs` — what provenance shows the run WROTE — whatever the owner
/// decides (a sent message isn't there either).
#[tokio::test]
async fn test_a_held_write_counts_past_a_full_log_and_is_never_shown_as_written() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "busy-agent", json!({}));
    let clearance = hearthloom_core::store::Clearance::check(&json!({
        "memory": "compartments", "compartments": ["area:work"], "talk": ["owner"],
    }))
    .unwrap();
    super::clearance::set_clearance(&state, &agent.id, &clearance, &owner()).unwrap();
    let key = agent_key(&state, &agent);
    let app = crate::http::router(state.clone());
    let send = |text: &str| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": "send", "arguments": {"to": "owner", "text": text}}})
    };
    let run = |request: &str| {
        let task = state
            .store
            .create_agent_task(
                &owner(),
                None,
                Some(&agent.id),
                request,
                "Brief.",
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
    };
    let outputs = |task: &str| state.store.agent_task(task).unwrap().unwrap().outputs;

    // a run that wrote 200 things, then a message held for the owner
    let busy = run("write everything");
    for i in 0..200 {
        state
            .store
            .add_agent_task_output(&busy, "note", &format!("nt_{i:03}"))
            .unwrap();
    }
    let full = outputs(&busy);
    let (_, body) = call(&app, "POST", "/mcp", send("the notes are done"), &key).await;
    let sent: Value =
        serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(sent["status"], "held", "{sent}");
    state
        .store
        .set_agent_task_status(&owner(), &busy, "done", None, None, None)
        .unwrap();
    // a run whose one message is held, then refused by the owner
    let quiet = run("say one thing");
    let (_, body) = call(&app, "POST", "/mcp", send("one thing"), &key).await;
    let refused: Value =
        serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(refused["status"], "held", "{refused}");
    super::coordination::decide_held(&state, refused["id"].as_str().unwrap(), false).unwrap();
    state
        .store
        .set_agent_task_status(&owner(), &quiet, "done", None, None, None)
        .unwrap();

    assert_eq!(outputs(&busy), full, "what it wrote is as it was");
    assert_eq!(
        outputs(&quiet),
        json!([]),
        "a held message isn't something the run wrote"
    );
    let month = supervision::month(&state, &agent.id, chrono::Utc::now().date_naive()).unwrap();
    assert_eq!(month["runs"], 2, "{month}");
    assert_eq!(
        month["needed_approval"], 2,
        "both runs put a write to the owner: {month}"
    );
}

/// A HELD WRITE OF AN AGENT RUNNING TWO TASKS AT ONCE COUNTS ON EACH: its
/// key is shared by both, so the write names neither run (`writer_taint`),
/// and it is counted on every task the agent is running — neither run is
/// left out of the month as one that put nothing to the owner.
#[tokio::test]
async fn test_a_held_write_while_two_tasks_run_counts_on_each() {
    let (state, _tmp) = state();
    let agent = new_agent(&state, "twin-agent", json!({}));
    let clearance = hearthloom_core::store::Clearance::check(&json!({
        "memory": "compartments", "compartments": ["area:work"], "talk": ["owner"],
    }))
    .unwrap();
    super::clearance::set_clearance(&state, &agent.id, &clearance, &owner()).unwrap();
    let key = agent_key(&state, &agent);
    let app = crate::http::router(state.clone());
    let run = |request: &str| {
        let task = state
            .store
            .create_agent_task(
                &owner(),
                None,
                Some(&agent.id),
                request,
                "Brief.",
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
    };
    let runs = [run("the first"), run("the second")];
    let send = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "send", "arguments": {"to": "owner", "text": "both are done"}}});
    let (status, body) = call(&app, "POST", "/mcp", send, &key).await;
    assert_eq!(status, StatusCode::OK);
    let sent: Value =
        serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(sent["status"], "held", "{sent}");
    // the count as the agents leg carries it
    let held = |task: &str| -> i64 {
        state.store.agents_sync_export("").unwrap()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == task)
            .and_then(|row| row["held_writes"].as_i64())
            .unwrap_or(-1)
    };
    for task in &runs {
        assert_eq!(held(task), 1, "counted on {task}");
        state
            .store
            .set_agent_task_status(&owner(), task, "done", None, None, None)
            .unwrap();
    }
    let month = supervision::month(&state, &agent.id, chrono::Utc::now().date_naive()).unwrap();
    assert_eq!(month["runs"], 2, "{month}");
    assert_eq!(
        month["needed_approval"], 2,
        "neither run is left out: {month}"
    );
}
