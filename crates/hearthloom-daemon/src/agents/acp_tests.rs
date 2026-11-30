//! The ACP bridge (0.5.102, agents/acp.rs) against a stand-in ACP agent:
//! every permission it asks for is decided by Hearthloom and answered with
//! its own once-only option; its reply becomes the task's result; a stop
//! ends it; its task is tainted from the start (it acts unseen too).

use std::path::{Path, PathBuf};

use serde_json::json;

use super::acp;
use super::order_tests::{new_agent, owner, state};
use super::*;

/// A stand-in ACP agent: hello, a session, then a turn that asks to write a
/// file and says which option it was given. With `$1` = "slow" it waits
/// after its permission answer, for a stop to end it.
const FAKE_AGENT: &str = r#"#!/bin/sh
mode="$1"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9][0-9]*\),.*/\1/p')
  [ -n "$id" ] || id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"jsonrpc".*/\1/p')
  [ -n "$id" ] || id=$(printf '%s' "$line" | sed -n 's/.*"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id" ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/prompt"'*)
      if [ "$mode" = "split" ]; then
        # one message in two writes, a tick apart: none of it may be lost
        printf '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission",'
        sleep 2
      else
        printf '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission",'
      fi
      printf '"params":{"sessionId":"s1","toolCall":{"toolCallId":"c1","name":"write_file","kind":"edit","rawInput":{"Path":"x.txt"}},"options":[{"optionId":"always","name":"Always","kind":"allow_always"},{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}\n'
      IFS= read -r answer
      chosen=$(printf '%s' "$answer" | sed -n 's/.*"optionId":"\([a-z]*\)".*/\1/p')
      [ -n "$chosen" ] || chosen=cancelled
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking "}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"permission: %s"}}}}\n' "$chosen"
      if [ "$mode" = "slow" ]; then sleep 60; fi
      if [ "$mode" = "cancel" ]; then stop=cancelled; else stop=end_turn; fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"%s"}}\n' "$id" "$stop" ;;
  esac
done
"#;

fn fake(root: &Path) -> PathBuf {
    let script = root.join("fake-acp.sh");
    std::fs::write(&script, FAKE_AGENT).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

/// A profile that runs the stand-in, with `mode` as its argument.
fn profile(mode: &'static [&'static str]) -> acp::Profile {
    acp::Profile {
        program: "fake-acp.sh",
        args: mode,
        path_key: "agy_path",
        label: "the stand-in",
    }
}

fn agent_with(state: &AppState, root: &Path, script: &Path) -> AgentRow {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut agent = new_agent(
        state,
        "Gem",
        json!({"workdir": work.display().to_string(), "agy_path": script.display().to_string()}),
    );
    agent.harness = "antigravity".into();
    agent
}

fn running_task(state: &AppState, agent: &AgentRow) -> AgentTaskRow {
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .set_agent_task_status(&owner(), &task.id, "running", None, None, None)
        .unwrap()
}

/// A refused permission is answered with the agent's own once-only reject;
/// an allowed one with allow ONCE, never "always"; the reply (not its
/// thoughts) is the result.
#[tokio::test]
async fn test_every_permission_is_decided_by_hearthloom() {
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    state
        .store
        .set_policy(&owner(), &agent.id, &json!({"modes": {"files": "never"}}))
        .unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &profile(&[]))
        .await
        .unwrap();
    assert_eq!(out, "permission: deny");

    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto"}, "taint_guard": false}),
        )
        .unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &profile(&[]))
        .await
        .unwrap();
    assert_eq!(out, "permission: allow", "once, never always");
}

/// The kind the agent gives a call decides its class; an option list with
/// no once-only allow answers no "always".
#[test]
fn test_a_calls_kind_decides_its_class_and_always_is_never_chosen() {
    let (name, input) = acp::decided_as(&json!({"kind": "execute", "name": "run_shell",
        "rawInput": {"command": "ls"}}));
    assert_eq!(name, "acp:execute:run_shell");
    assert_eq!(input["command"], "ls");
    assert_eq!(classify_tool(&name), "files");
    // the kind is the agent's own word: it never lowers a call below files
    assert_eq!(classify_tool("acp:read:read_file"), "files");
    assert_eq!(classify_tool("acp:think:anything"), "files");
    assert_eq!(classify_tool("acp:fetch:fetch_url"), "web");
    assert_eq!(
        classify_tool("acp:other:send_email"),
        "other",
        "never by name"
    );
    assert_eq!(
        acp::option_for(&json!([{"optionId": "a", "kind": "allow_always"}]), true),
        None
    );
    assert_eq!(
        acp::option_for(&json!([{"optionId": "r", "kind": "reject_always"}]), false),
        Some("r".into())
    );
}

/// A message that arrives in two writes, a tick apart, is read whole; a
/// turn the agent didn't end itself isn't a finished task.
#[tokio::test]
async fn test_a_split_message_is_read_whole_and_a_cancelled_turn_isnt_done() {
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    state
        .store
        .set_policy(&owner(), &agent.id, &json!({"modes": {"files": "never"}}))
        .unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &profile(&["split"]))
        .await
        .unwrap();
    assert_eq!(out, "permission: deny");
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &profile(&["cancel"]))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("before finishing"), "{err}");
}

/// A stop ends the turn and the process.
#[tokio::test]
async fn test_a_stop_ends_an_acp_run() {
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto"}, "taint_guard": false}),
        )
        .unwrap();
    let task = running_task(&state, &agent);
    let (st, id) = (state.clone(), task.id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        st.store
            .set_agent_task_status(&owner(), &id, "cancelled", None, None, None)
            .unwrap();
    });
    let started = std::time::Instant::now();
    let err = acp::run(&state, &agent, &task, &profile(&["slow"]))
        .await
        .unwrap_err();
    assert_eq!(format!("{err}"), "stopped");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}

/// The harness is partial: its runs are tainted from the start, and
/// dispatch judges everything it can do.
#[test]
fn test_an_acp_harness_is_partial() {
    let h = harness("antigravity").unwrap();
    assert_eq!(h.depth, "partial");
    assert!(!h.sees_every_action());
    assert!(!h.envelope);
}
