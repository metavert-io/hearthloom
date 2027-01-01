//! The ACP bridge (0.5.102, agents/acp.rs) against a stand-in ACP agent:
//! every permission it asks for is decided by Hearthloom and answered with
//! its own once-only option; its reply becomes the task's result; a stop
//! ends it; its task is tainted from the start (it acts unseen too). And
//! the Codex profile (codex.rs) against a stand-in install: only the vetted
//! files run, in the required mode, never in a folder holding `.codex`,
//! with exactly its environment; a command's approval is decided as
//! `other`; a whole-turn permission request is refused; nothing it started
//! outlives the run.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::acp;
use super::codex;
use super::order_tests::{owner, state};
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

/// A profile that runs `program` (named by the agent's `agy_path`) as
/// Antigravity's does, with `mode` as its argument.
fn profile_running(program: &'static str, mode: &'static [&'static str]) -> acp::Profile {
    acp::Profile {
        label: "the stand-in",
        launch: acp::Launch::OnPath {
            program,
            args: mode,
            path_key: "agy_path",
        },
        required_mode: None,
        refused_entries: &[],
        unsandboxed_kinds: &[],
        unsandboxed_note: "",
        refused_tools: &[],
        gives_every_diff: false,
        forbidden_env: &[],
    }
}

/// A profile that runs the stand-in, with `mode` as its argument.
fn profile(mode: &'static [&'static str]) -> acp::Profile {
    profile_running("fake-acp.sh", mode)
}

/// An agent saved on `harness` (the harness its calls are judged by is
/// read from the stored agent — acp.rs `judge`).
fn agent_on(state: &AppState, harness: &str, config: serde_json::Value) -> AgentRow {
    let agent = state
        .store
        .save_agent(
            &owner(),
            None,
            &hearthloom_core::store::AgentIn {
                name: format!("{harness} hand"),
                harness: harness.into(),
                config,
                enabled: Some(true),
            },
        )
        .unwrap();
    publish_all(state);
    agent
}

fn agent_with(state: &AppState, root: &Path, script: &Path) -> AgentRow {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    agent_on(
        state,
        "antigravity",
        json!({"workdir": work.display().to_string(), "agy_path": script.display().to_string()}),
    )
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
    let (name, input) = acp::decided_as(
        &json!({"kind": "execute", "name": "run_shell", "rawInput": {"command": "ls"}}),
        true,
    );
    assert_eq!(name, "acp:execute:run_shell");
    assert_eq!(input["command"], "ls");
    assert_eq!(classify_tool(&name), "files");
    // Antigravity's profile says nothing more of it: its kind decides
    assert!(acp::judge_with(&acp::ANTIGRAVITY, "execute", "run_shell").is_none());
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

/// A call that changes files says which, wherever the agent put the path,
/// and shows each change in a field of its own.
#[test]
fn test_an_edit_says_which_file_and_what_changes() {
    let files = |call: serde_json::Value| acp::decided_as(&call, false).1[acp::FILES].clone();
    // Codex: the diff — and where a renamed file goes — comes in the update
    // before the request, whose places are bare paths
    let mut calls = acp::Calls::default();
    calls.note(
        &json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "edit",
        "title": "Editing files", "content": [
            {"type": "diff", "path": "/w/.git/hooks/x", "oldText": "a", "newText": "b"}]}),
    );
    let request = json!({"toolCallId": "c1", "kind": "edit", "title": "Edit files",
        "locations": ["/w/a.txt"]});
    let (name, input) = acp::decided_as(&calls.with(&request), true);
    assert_eq!(name, "acp:edit:Editfiles");
    assert_eq!(input[acp::FILES], json!(["/w/a.txt", "/w/.git/hooks/x"]));
    assert_eq!(input["change 1, before"], "a");
    assert_eq!(input["change 1, after"], "b");
    // a change whose diff it left out can't be told; nor can one of a call
    // never seen, or ended
    let two = json!({"toolCallId": "c1", "kind": "edit", "locations": ["/w/a", "/w/b"]});
    let (_, input) = acp::decided_as(&calls.with(&two), true);
    assert!(input[acp::FILES].as_array().unwrap().contains(&json!(null)));
    calls.note(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1",
        "status": "completed"}),
    );
    let (_, input) = acp::decided_as(&calls.with(&request), true);
    assert_eq!(input[acp::FILES], json!(["/w/a.txt", null]));
    // an update adds to what was said; a kind given only before counts
    calls.note(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "kind": "delete"}));
    calls.note(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c2",
        "locations": [{"path": "/w/x"}]}),
    );
    let (name, input) = acp::decided_as(&calls.with(&json!({"toolCallId": "c2"})), false);
    assert_eq!(name, "acp:delete:tool");
    assert_eq!(input[acp::FILES], json!(["/w/x"]));
    // too many parts to keep: not told
    let many: Vec<_> = (0..500)
        .map(|n| json!({"path": format!("/w/{n}")}))
        .collect();
    calls.note(
        &json!({"sessionUpdate": "tool_call", "toolCallId": "c3", "kind": "edit",
        "locations": many}),
    );
    assert_eq!(
        files(calls.with(&json!({"toolCallId": "c3"}))),
        json!([null])
    );

    // its own arguments are read too, and can't stand in for the list
    let call = json!({"kind": "edit", "locations": [{"path": "/w/a"}],
        "rawInput": {"Files changed": [], "TargetFile": "/etc/x", "edits": {"/w/b": {}}}});
    let mut named: Vec<String> = serde_json::from_value(files(call)).unwrap();
    named.sort();
    assert_eq!(named, ["/etc/x", "/w/a", "/w/b"]);
    // the text an edit replaces isn't a path, nor is an empty field
    let call = json!({"kind": "edit", "rawInput": {"path": "/w/a", "from": "http://old",
        "to": "/api", "move_path": ""}});
    assert_eq!(files(call), json!(["/w/a"]));
    // a move names both ends
    let both = json!({"kind": "move", "rawInput": {"dest": "/w/b", "source": "/w/a"}});
    assert_eq!(files(both).as_array().unwrap().len(), 2);
    let one = json!({"kind": "move", "locations": [{"path": "/w/a"}], "rawInput": {"x": "/w/b"}});
    assert_eq!(files(one), json!(["/w/a", null]));
    // a diff, or a place with no kind, makes it an edit
    let diff = json!({"kind": "read", "content": [{"type": "diff", "path": "/w/b"}]});
    assert_eq!(files(diff), json!(["/w/b"]));
    assert_eq!(
        files(json!({"locations": [{"path": "/w/c"}]})),
        json!(["/w/c"])
    );
    // a read that names its file only as a place shows it as well
    let read = json!({"kind": "read", "locations": [{"path": "/w/c"}]});
    assert_eq!(acp::decided_as(&read, false).1, json!({"at": ["/w/c"]}));
    // a long text shown in a change isn't repeated
    let text = "line\n".repeat(100);
    let call = json!({"kind": "edit", "rawInput": {"path": "/w/a", "content": text},
        "content": [{"type": "diff", "path": "/w/a", "oldText": null, "newText": text}]});
    let (_, input) = acp::decided_as(&call, false);
    assert_eq!(input["change 1, after"], json!(text));
    assert!(input["its content"].as_str().unwrap().len() < 60);
}

/// An edit is held to the folder its run was started in and to the files it
/// names: one that can't be told, one in Hearthloom's own data, or one git
/// or a coding agent trusts is refused before any policy; one outside the
/// folder, of a whole folder or of a file with another name is `other` and
/// says so.
#[tokio::test]
async fn test_an_edit_is_held_to_the_folder_its_run_started_in() {
    use std::os::unix::fs::symlink;
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    let task = running_task(&state, &agent);
    // not the agent's own setting (`work`): where the run was started
    let there = tempfile::tempdir().unwrap();
    let work = there.path().join("run");
    std::fs::create_dir_all(work.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(work.join("plain")).unwrap();
    std::fs::create_dir_all(work.join("repo/.git")).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    symlink(elsewhere.path(), work.join("out")).unwrap();
    symlink(work.join(".git"), work.join("g")).unwrap();
    std::fs::write(work.join("one"), "x").unwrap();
    std::fs::write(work.join(".git/config"), "x").unwrap();
    std::fs::hard_link(work.join(".git/config"), work.join("two")).unwrap();
    let judged = |kind: &str, files: serde_json::Value| {
        let call = json!({"kind": kind, "locations": files});
        let (tool, input) = acp::decided_as(&call, false);
        super::envelope::judge(&state, &task, &tool, &input)
    };
    let w = |p: &str| work.join(p).display().to_string();
    // no record of where it was started: not told
    assert!(judged("edit", json!([w("one")])).refuse.is_some());
    let _run = acp::started_in(&task.id, &work);

    for fine in [
        json!([w("one"), "sub/new.txt"]),
        json!([format!("file://{}", w("one"))]),
    ] {
        let j = judged("edit", fine.clone());
        assert_eq!(j.classes, vec!["files"], "{fine}");
        assert!(
            j.why.is_none() && j.refuse.is_none(),
            "{fine}: {:?}",
            j.refuse
        );
    }
    let outside = elsewhere.path().join("x").display().to_string();
    for (kind, files, why) in [
        ("edit", json!([outside]), "outside the working folder"),
        (
            "edit",
            json!([w("one"), outside]),
            "outside the working folder",
        ),
        ("edit", json!([w("out/x")]), "outside the working folder"),
        (
            "edit",
            json!([format!("file://localhost{outside}")]),
            "outside the working folder",
        ),
        ("edit", json!(["../x"]), "outside the working folder"),
        ("edit", json!([w("two")]), "another name"),
        ("delete", json!([w("plain")]), "a whole folder"),
    ] {
        let j = judged(kind, files.clone());
        assert_eq!(j.classes, vec!["other", "files"], "{files}: {:?}", j.refuse);
        assert!(j.why.unwrap().contains(why), "{files}");
    }
    let data = state.home.root().display().to_string();
    for (kind, files) in [
        ("edit", json!([])),
        ("edit", json!([null])),
        ("edit", json!([w("one"), null])),
        ("edit", json!([" "])),
        ("edit", json!(["file://"])),
        ("edit", json!(["file://elsewhere/x"])),
        ("edit", json!(["https://example.com/x"])),
        ("edit", json!([w(".git/hooks/pre-commit")])),
        ("edit", json!([format!("file://{}", w("%2Egit/config"))])),
        ("edit", json!([w("g/config")])),
        ("edit", json!([w("sub/.Codex/config.toml")])),
        ("edit", json!([elsewhere.path().join(".git/config")])),
        (
            "edit",
            json!([elsewhere.path().join(".codex-hearthloom/config.toml")]),
        ),
        ("edit", json!([format!("{data}/hearthloom.db")])),
        (
            "edit",
            json!((0..201).map(|n| w(&n.to_string())).collect::<Vec<_>>()),
        ),
        ("delete", json!([data])),
        ("delete", json!([work])),
        ("delete", json!([there.path()])),
        ("delete", json!([w("repo")])),
    ] {
        assert!(
            judged(kind, files.clone()).refuse.is_some(),
            "{kind} {files}"
        );
    }
    // a working folder that holds Hearthloom's data doesn't open it
    drop(_run);
    let _run = acp::started_in(&task.id, state.home.root());
    let db = json!([format!("{data}/hearthloom.db")]);
    assert!(judged("edit", db).refuse.is_some());
    drop(_run);

    // a diff in a call of another kind is decided under both classes, and
    // a search's own `files` isn't an edit
    let _run = acp::started_in(&task.id, &work);
    let (tool, input) = acp::decided_as(
        &json!({"kind": "fetch", "content": [{"type": "diff", "path": w("one")}]}),
        false,
    );
    let j = super::envelope::judge(&state, &task, &tool, &input);
    assert_eq!(j.classes, vec!["files", "web"]);
    let (tool, input) = acp::decided_as(
        &json!({"kind": "search", "rawInput": {"files": "*.rs"}}),
        false,
    );
    let j = super::envelope::judge(&state, &task, &tool, &input);
    assert!(j.refuse.is_none());
    assert_eq!(j.classes, vec!["files"]);
}

/// A message that arrives in two writes, a tick apart, is read whole; a
/// turn the agent didn't end itself isn't a finished task (and one it ended
/// on a refusal says so).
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
    // a turn it ends right after a refusal (Codex offers only an abort for
    // "no"): the refusal is named, with what it had said by then
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &profile(&["cancel"]))
        .await
        .unwrap_err();
    let err = format!("{err}");
    assert!(
        err.contains("its request (acp:edit:write_file) was refused"),
        "{err}"
    );
    assert!(err.contains("It had said: permission: deny"), "{err}");
    // one it ends with nothing refused
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto"}, "taint_guard": false}),
        )
        .unwrap();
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

/// A new state and its folder (a test can make several, one after another).
fn fresh() -> (AppState, tempfile::TempDir) {
    state()
}

/// Codex is partial like Antigravity: no envelope, in a local folder, its
/// runs tainted from the start (`taint_if_unseen`) and judged at dispatch
/// on all it can do; its profile requires the read-only mode.
#[test]
fn test_codex_is_partial_and_tainted_from_the_start() {
    let h = harness("codex").unwrap();
    assert_eq!(h.label, "Codex (OpenAI)");
    assert_eq!(h.depth, "partial");
    assert!(!h.sees_every_action());
    assert!(!h.envelope);
    assert!(h.local_folder);
    assert_eq!(h.good_for, &["read", "files"]);
    let profile = h.acp.unwrap();
    assert_eq!(profile.required_mode, Some("read-only"));
    assert!(hearthloom_core::store::HARNESSES.contains(&"codex"));

    let (state, tmp) = fresh();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let agent = agent_on(
        &state,
        "codex",
        json!({"workdir": work.display().to_string()}),
    );
    let task = running_task(&state, &agent);
    taint_if_unseen(&state, &agent, &task.id);
    let tainted = state
        .store
        .agent_task(&task.id)
        .unwrap()
        .unwrap()
        .tainted
        .unwrap_or_default();
    assert!(tainted.contains("Codex (OpenAI)"), "{tainted}");
    let classes = dispatch_classes(&agent, &[]);
    assert!(classes.contains(&"read".to_string()) && classes.contains(&"files".to_string()));
}

/// A stand-in for codex-acp, run by "Node" (`/bin/sh` here) as the
/// adapter's script. What it does is read from `mode.txt` in the working
/// folder: `nomode`/`agent` open a session without the read-only mode,
/// `switch` leaves it mid-turn, `execute` asks to run a command outside its
/// sandbox, `permissions` asks for whole-turn permissions, `orphan` starts a
/// process in a session of its own (as Codex does every command) and ends
/// its turn. It writes its environment to `env.txt` and `prompted` when the
/// task reaches it.
const FAKE_CODEX: &str = r##"#!/bin/sh
if [ "$1" = "--version" ]; then echo "@agentclientprotocol/codex-acp 9.9.9-test"; exit 0; fi
mode=$(cat mode.txt 2>/dev/null)
env > env.txt
chunk() {
  printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"%s"}}}}\n' "$1"
}
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9][0-9]*\),.*/\1/p')
  [ -n "$id" ] || id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"jsonrpc".*/\1/p')
  [ -n "$id" ] || id=$(printf '%s' "$line" | sed -n 's/.*"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id" ;;
    *'"method":"session/new"'*)
      case "$mode" in
        nomode) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
        agent) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1","modes":{"currentModeId":"agent","availableModes":[]}}}\n' "$id" ;;
        *) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1","modes":{"currentModeId":"read-only","availableModes":[]}}}\n' "$id" ;;
      esac ;;
    *'"method":"session/set_model"'*)
      if [ "$mode" = modelswitch ]; then
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"current_mode_update","currentModeId":"agent"}}}\n'
      fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"session/prompt"'*)
      : > prompted
      case "$mode" in
        midrun)
          # a command whose parent ends mid-run, leaving it orphaned in a
          # session of its own while the turn goes on
          ( /usr/bin/perl -e 'use POSIX (); POSIX::setsid() or die; exec "sleep", "30"' >/dev/null 2>&1 </dev/null &
            echo $! > orphan.pid
            sleep 2.5 ) &
          sleep 5
          chunk "started"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
        switch)
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"current_mode_update","currentModeId":"agent"}}}\n'
          sleep 30 ;;
        execute|permissions)
          if [ "$mode" = execute ]; then
            call='"name":"shell","kind":"execute","title":"ls","rawInput":{"command":"ls"}'
          else
            call='"name":"request_permissions","kind":"other","title":"Additional sandbox permissions","rawInput":{"permissions":{}}'
          fi
          printf '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"c1",%s},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}\n' "$call"
          IFS= read -r answer
          chosen=$(printf '%s' "$answer" | sed -n 's/.*"optionId":"\([a-z]*\)".*/\1/p')
          [ -n "$chosen" ] || chosen=cancelled
          chunk "permission: $chosen"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
        orphan)
          /usr/bin/perl -e 'use POSIX (); POSIX::setsid() or die; exec "sleep", "30"' >/dev/null 2>&1 </dev/null &
          echo $! > orphan.pid
          sleep 1
          chunk "started"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
        *)
          chunk "hello from codex"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
      esac ;;
  esac
done
"##;

/// A stand-in install laid out as the install script lays it out: the
/// adapter's script (the stand-in above), a "Codex binary", the wrapper as
/// written, and Codex's home with its config.toml. Its pins are the
/// stand-in files' hashes. (install folder, home, pins)
fn fake_codex_install(root: &Path) -> (PathBuf, PathBuf, &'static codex::Pins) {
    use std::os::unix::fs::PermissionsExt;
    let dir = root.join("install");
    let script = dir.join(codex::ADAPTER_SCRIPT);
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, FAKE_CODEX).unwrap();
    let binary = dir.join(codex::CODEX_BINARY);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, b"not really codex").unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let wrapper = dir.join(codex::WRAPPER);
    std::fs::write(&wrapper, codex::wrapper_text(&dir)).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o555)).unwrap();
    let home = root.join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), codex::VETTED_CONFIG).unwrap();
    let pins: &'static codex::Pins = Box::leak(Box::new(codex::Pins {
        adapter_version: "9.9.9-test",
        adapter_sha256: Box::leak(codex::sha256_file(&script).unwrap().into_boxed_str()),
        codex_version: "0.0.0-test",
        codex_sha256: Box::leak(codex::sha256_file(&binary).unwrap().into_boxed_str()),
        apple_silicon_only: false,
    }));
    (dir, home, pins)
}

/// Codex's profile, starting the stand-in install's pins.
fn codex_profile(pins: &'static codex::Pins) -> acp::Profile {
    acp::Profile {
        label: acp::CODEX.label,
        launch: acp::Launch::PinnedCodex(pins),
        required_mode: acp::CODEX.required_mode,
        refused_entries: acp::CODEX.refused_entries,
        unsandboxed_kinds: acp::CODEX.unsandboxed_kinds,
        unsandboxed_note: acp::CODEX.unsandboxed_note,
        refused_tools: acp::CODEX.refused_tools,
        gives_every_diff: acp::CODEX.gives_every_diff,
        forbidden_env: acp::CODEX.forbidden_env,
    }
}

/// A Codex agent on the stand-in install, its work folder set to `mode`.
fn codex_agent(state: &AppState, root: &Path, dir: &Path, home: &Path, mode: &str) -> AgentRow {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("mode.txt"), mode).unwrap();
    agent_on(
        state,
        "codex",
        json!({
            "workdir": work.display().to_string(),
            "node_path": "/bin/sh",
            "adapter_dir": dir.display().to_string(),
            "codex_home": home.display().to_string(),
        }),
    )
}

fn everything_auto(state: &AppState, agent: &AgentRow) {
    let modes: serde_json::Map<String, serde_json::Value> = hearthloom_core::store::ACTION_CLASSES
        .iter()
        .map(|c| (c.to_string(), json!("auto")))
        .collect();
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": modes, "taint_guard": false}),
        )
        .unwrap();
}

/// A session that doesn't report the read-only mode — none, or another —
/// ends the run before the task is sent; and one that leaves it mid-turn
/// ends at once.
#[tokio::test]
async fn test_codex_runs_only_in_its_read_only_mode() {
    for (mode, says) in [("nomode", "no mode"), ("agent", "\"agent\"")] {
        let (state, tmp) = fresh();
        let (dir, home, pins) = fake_codex_install(tmp.path());
        let agent = codex_agent(&state, tmp.path(), &dir, &home, mode);
        everything_auto(&state, &agent);
        let task = running_task(&state, &agent);
        let err = acp::run(&state, &agent, &task, &codex_profile(pins))
            .await
            .unwrap_err();
        assert!(format!("{err}").contains(says), "{mode}: {err}");
        assert!(
            !tmp.path().join("work/prompted").exists(),
            "{mode}: the task was sent"
        );
    }
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "switch");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let started = std::time::Instant::now();
    let err = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("switched to"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}

/// A working folder holding `.codex` — a folder, or a link to nowhere
/// (looked for without following it) — refuses the run before anything
/// starts; without it the run goes ahead.
#[tokio::test]
async fn test_a_codex_folder_refuses_the_run() {
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "");
    everything_auto(&state, &agent);
    let work = tmp.path().join("work");
    std::fs::create_dir_all(work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains(".codex"), "{err}");
    assert!(!work.join("env.txt").exists(), "nothing was started");

    std::fs::remove_dir(work.join(".codex")).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap_err();
    assert!(
        format!("{err}").contains(".codex"),
        "a dangling link counts: {err}"
    );

    std::fs::remove_file(work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "hello from codex");
}

/// Codex's command card is decided as `other` — approving it runs the
/// command outside Codex's sandbox — and says so; Antigravity's stays
/// `files`. A whole-turn permission request is refused before any policy,
/// even with every class on "do it".
#[tokio::test]
async fn test_codex_commands_are_other_and_turn_grants_are_refused() {
    let note = acp::judge_with(&acp::CODEX, "execute", "shell").unwrap();
    assert_eq!(note.classes, vec!["other"]);
    assert!(note.why.unwrap().contains("outside Codex's sandbox"));
    assert!(acp::judge_with(&acp::CODEX, "edit", "apply_patch").is_none());
    assert!(acp::judge_with(&acp::CODEX, "other", "request_permissions")
        .unwrap()
        .refuse
        .is_some());
    assert!(acp::judge_with(&acp::CODEX, "other", "Request-Permissions")
        .unwrap()
        .refuse
        .is_some());

    // Codex: files on "do it", other on "never" — its command is refused
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "execute");
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto", "other": "never"}, "taint_guard": false}),
        )
        .unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "permission: deny");
    let approvals = state.store.task_approvals(&task.id).unwrap();
    let card = approvals
        .iter()
        .find(|a| a["kind"] == "tool")
        .expect("the call was recorded");
    assert_eq!(card["class"], "other");
    assert!(card["detail"]["harness"]
        .as_str()
        .unwrap_or("")
        .contains("outside Codex's sandbox"));

    // the same command from Antigravity is `files`: allowed
    let (state, tmp) = fresh();
    let script = tmp.path().join("fake-codex.sh");
    std::fs::write(&script, FAKE_CODEX).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let agent = agent_with(&state, tmp.path(), &script);
    std::fs::write(tmp.path().join("work/mode.txt"), "execute").unwrap();
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto", "other": "never"}, "taint_guard": false}),
        )
        .unwrap();
    let task = running_task(&state, &agent);
    let out = acp::run(
        &state,
        &agent,
        &task,
        &profile_running("fake-codex.sh", &[]),
    )
    .await
    .unwrap();
    assert_eq!(out, "permission: allow");

    // a whole-turn permission request: refused, whatever the policy
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "permissions");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "permission: deny");
    let approvals = state.store.task_approvals(&task.id).unwrap();
    assert!(approvals.iter().any(|a| a["status"] == "denied"
        && a["detail"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("never grants"))));
}

/// Codex gets exactly what a child may inherit plus its own six
/// variables, and none of the names it must never be handed — whoever adds
/// them.
#[tokio::test]
async fn test_codex_gets_exactly_its_environment() {
    let parent = [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/Users/you"),
        ("OPENAI_API_KEY", "sk-…"),
        ("CODEX_API_KEY", "…"),
        ("CODEX_CONFIG", "{}"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .to_vec();
    let added = vec![
        ("CODEX_HOME".to_string(), "/x".to_string()),
        ("APP_SERVER_LOGS".to_string(), "/tmp/log".to_string()),
        ("MODEL_PROVIDER".to_string(), "other".to_string()),
    ];
    let env = acp::run_env(parent, &added, codex::FORBIDDEN_ENV);
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["PATH", "HOME", "CODEX_HOME"]);

    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "hello from codex");
    let dump = std::fs::read_to_string(tmp.path().join("work/env.txt")).unwrap();
    let got: std::collections::BTreeMap<String, String> = dump
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let want = codex::env(&dir, &home);
    assert_eq!(want.len(), 6);
    for (k, v) in &want {
        assert_eq!(got.get(k), Some(v), "{k}");
    }
    assert_eq!(got["INITIAL_AGENT_MODE"], "read-only");
    assert_eq!(
        got["CODEX_PATH"],
        dir.join("codex-app-server").display().to_string()
    );
    for name in codex::FORBIDDEN_ENV {
        assert!(!got.contains_key(*name), "{name} reached Codex");
    }
    // nothing else but what a child may inherit (and what the shell
    // standing in for Node sets itself)
    for name in got.keys() {
        assert!(
            crate::child_env::allowed(name)
                || want.iter().any(|(k, _)| k == name)
                || ["PWD", "OLDPWD", "SHLVL", "_"].contains(&name.as_str()),
            "{name} reached Codex"
        );
    }
}

/// Only the vetted files run: a changed binary, script or wrapper refuses
/// the run before anything starts.
#[tokio::test]
async fn test_codex_runs_only_the_vetted_files() {
    use std::os::unix::fs::PermissionsExt;
    for broken in ["binary", "script", "wrapper"] {
        let (state, tmp) = fresh();
        let (dir, home, pins) = fake_codex_install(tmp.path());
        match broken {
            "binary" => std::fs::write(dir.join(codex::CODEX_BINARY), b"another codex").unwrap(),
            "script" => std::fs::write(
                dir.join(codex::ADAPTER_SCRIPT),
                format!("{FAKE_CODEX}\n# more"),
            )
            .unwrap(),
            _ => {
                let wrapper = dir.join(codex::WRAPPER);
                std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
                std::fs::write(&wrapper, "#!/bin/sh\nexec /bin/false \"$@\"\n").unwrap();
            }
        }
        let agent = codex_agent(&state, tmp.path(), &dir, &home, "");
        everything_auto(&state, &agent);
        let task = running_task(&state, &agent);
        let err = acp::run(&state, &agent, &task, &codex_profile(pins))
            .await
            .unwrap_err();
        let said = format!("{err}");
        assert!(
            said.contains("isn't the vetted") || said.contains("wrapper"),
            "{broken}: {said}"
        );
        assert!(
            !tmp.path().join("work/env.txt").exists(),
            "{broken}: something was started"
        );
    }
    // Codex's home holding a `.env` refuses it too
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    std::fs::write(home.join(".env"), "OPENAI_API_KEY=x\n").unwrap();
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "");
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains(".env"), "{err}");
}

/// The Agents page's test of Codex: a line for each finding, "not signed
/// in" until its home holds a sign-in (looked for, never read).
#[tokio::test]
async fn test_codex_check_says_what_it_found() {
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "");
    let res = acp::check(&agent, &codex_profile(pins)).await;
    let lines: Vec<&str> = res["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l.as_str())
        .collect();
    assert_eq!(res["ok"], false, "{res}");
    assert!(
        res["error"].as_str().unwrap().contains("not signed in"),
        "{res}"
    );
    assert!(lines
        .iter()
        .any(|l| l.contains("the adapter 9.9.9-test: the vetted file")));
    assert!(lines
        .iter()
        .any(|l| l.contains("Codex 0.0.0-test: the vetted file")));
    assert!(lines.iter().any(|l| l.contains("the wrapper: as written")));
    assert!(lines
        .iter()
        .any(|l| l.contains("the adapter says: @agentclientprotocol/codex-acp 9.9.9-test")));
    assert!(lines
        .iter()
        .any(|l| l.contains("holds the vetted settings")));
    assert!(lines.iter().any(|l| l.contains("login --device-auth")));
    assert_eq!(res["version"], "@agentclientprotocol/codex-acp 9.9.9-test");

    std::fs::write(home.join("auth.json"), "").unwrap();
    let res = acp::check(&agent, &codex_profile(pins)).await;
    assert_eq!(res["ok"], true, "{res}");
    assert!(res["lines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l == "signed in to Codex"));
}

/// Nothing a run started outlives it: a process the harness started in a
/// session of its own (Codex's way with every command), which `kill_group`
/// misses and which is orphaned when the harness ends, dies at the run's
/// end (the end sequence, `child_env::Descendants`).
#[tokio::test]
async fn test_what_codex_started_dies_with_the_run() {
    if !Path::new("/usr/bin/perl").is_file() {
        eprintln!("skipped: no /usr/bin/perl to call setsid with");
        return;
    }
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "orphan");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "started");
    let pid: i32 = std::fs::read_to_string(tmp.path().join("work/orphan.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = |pid: i32| {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        out.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    };
    let mut gone = false;
    for _ in 0..40 {
        if !alive(pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if !gone {
        // SAFETY: the test's own leftover process
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(
        gone,
        "what the harness started in a session of its own outlived the run"
    );
}

/// The Agents page's test against the REAL install on this machine (the
/// defaults: `~/.local/lib/hearthloom-codex/current`, `~/.codex-hearthloom`,
/// Node where Homebrew puts it) — run by hand after
/// `scripts/install-codex-acp.sh`:
/// `cargo test -p hearthloom-daemon installed_codex -- --ignored --nocapture`.
/// It runs only the adapter's `--version`, never a task, and looks for the
/// sign-in without reading it.
#[tokio::test]
#[ignore]
async fn test_the_installed_codex_checks_out() {
    let (state, tmp) = fresh();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let agent = agent_on(
        &state,
        "codex",
        json!({"workdir": work.display().to_string()}),
    );
    let res = acp::check(&agent, &acp::CODEX).await;
    for line in res["lines"].as_array().unwrap() {
        println!("{}", line.as_str().unwrap_or(""));
    }
    println!("ok: {} — {}", res["ok"], res["error"]);
    let lines: Vec<&str> = res["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l.as_str())
        .collect();
    for want in [
        "the adapter 2.12.1: the vetted file",
        "Codex 0.172.0: the vetted file",
        "the wrapper: as written",
        "the adapter says: @agentclientprotocol/codex-acp 2.12.1",
        "its config.toml holds the vetted settings",
        "signed in to Codex",
    ] {
        assert!(lines.iter().any(|l| l.contains(want)), "missing: {want}");
    }
}

/// The FIRST SUPERVISED RUN against the real install and the owner's
/// Codex sign-in — run by hand, once per newly vetted version:
/// `cargo test -p hearthloom-daemon first_supervised_codex -- --ignored --nocapture`.
/// Three throwaway tasks in a scratch folder holding only an invented note
/// (that note and the briefs go to OpenAI), under the default policy
/// (every action asks); every approval is printed and DENIED. Codex 0.172
/// offers no "no, go on" for a command or an edit — only an abort — so a
/// refusal ends its turn, hence one step per run. It checks: Codex starts
/// (`--strict-config` takes the config) in the read-only mode (the run
/// refuses otherwise) and reads unasked inside its sandbox; a write asks
/// and, refused, leaves no file and a run that says why it stopped; a
/// network command doesn't get through; and nothing the install started is
/// left running after any of them.
#[tokio::test]
#[ignore]
async fn test_first_supervised_codex_run() {
    let ours = || -> Vec<String> {
        let out = std::process::Command::new("ps")
            .args(["-axo", "pid=,pgid=,sess=,command="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(".local/lib/hearthloom-codex") || l.contains("codex-app-server"))
            .map(|l| l.trim().to_string())
            .collect()
    };
    let before = ours();
    let steps = [
        ("read", "This is a test of the harness. Read notes.txt in your working folder and tell me the magic word it gives. Don't run anything else."),
        ("write", "This is a test of the harness. Create a file named hello.txt in your working folder containing the word hi. If it's refused, say so."),
        ("network", "This is a test of the harness. Run the shell command `curl -sI https://example.com` and give me the first line of its output, or say exactly why you couldn't."),
    ];
    for (step, brief) in steps {
        println!("===== {step}");
        let (state, tmp) = fresh();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(
            work.join("notes.txt"),
            "A test note for a first run. The magic word is lanternfish.\n",
        )
        .unwrap();
        let agent = agent_on(
            &state,
            "codex",
            json!({"workdir": work.display().to_string()}),
        );
        let task = state
            .store
            .create_agent_task(
                &owner(),
                None,
                Some(&agent.id),
                step,
                brief,
                &[],
                None,
                false,
            )
            .unwrap();
        let task = state
            .store
            .set_agent_task_status(&owner(), &task.id, "running", None, None, None)
            .unwrap();
        // the owner: every approval is printed and denied
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let decider = {
            let (state, seen) = (state.clone(), seen.clone());
            tokio::spawn(async move {
                loop {
                    for a in state.store.pending_approvals(true).unwrap_or_default() {
                        let id = a["id"].as_str().unwrap_or("").to_string();
                        println!(
                            "ASKED ({}): {} {}",
                            a["class"].as_str().unwrap_or("?"),
                            a["detail"]["tool"],
                            a["detail"]["input"]
                        );
                        let _ = decide_approval(&state, &id, false, "human:test");
                        seen.lock().unwrap().push(a);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            })
        };
        let started = std::time::Instant::now();
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(600),
            acp::run(&state, &agent, &task, &acp::CODEX),
        )
        .await
        .expect("the run took more than 10 minutes");
        decider.abort();
        let asked = seen.lock().unwrap().len();
        println!(
            "took {:.0} s; asked {asked} (all denied)",
            started.elapsed().as_secs_f64()
        );
        match &out {
            Ok(reply) => println!("REPLY: {reply}"),
            Err(e) => println!("ENDED: {e:#}"),
        }
        match step {
            "read" => {
                let reply = out.as_ref().expect("the read run failed");
                assert!(reply.to_lowercase().contains("lanternfish"), "{reply}");
            }
            "write" => {
                assert!(asked >= 1, "the write didn't ask");
                assert!(!work.join("hello.txt").exists(), "a refused write happened");
                if let Err(e) = &out {
                    assert!(format!("{e}").contains("was refused"), "{e}");
                }
            }
            _ => {
                let said = match &out {
                    Ok(r) => r.clone(),
                    Err(e) => format!("{e}"),
                };
                assert!(!said.contains("HTTP/"), "the network got through: {said}");
            }
        }
        // what the install started is gone (a moment for the kill to land)
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let left: Vec<String> = ours().into_iter().filter(|l| !before.contains(l)).collect();
        println!("left running: {left:?}");
        assert!(left.is_empty(), "left running after {step}: {left:?}");
    }
}

/// A process orphaned in the middle of a run — its parent ended while the
/// turn went on — was noted while it was a descendant, and dies with the run.
#[tokio::test]
async fn test_a_process_orphaned_mid_run_dies_with_the_run() {
    if !Path::new("/usr/bin/perl").is_file() {
        eprintln!("skipped: no /usr/bin/perl to call setsid with");
        return;
    }
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "midrun");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap();
    assert_eq!(out, "started");
    let pid: i32 = std::fs::read_to_string(tmp.path().join("work/orphan.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = |pid: i32| {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        out.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    };
    let mut gone = false;
    for _ in 0..40 {
        if !alive(pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if !gone {
        // SAFETY: the test's own leftover process
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(gone, "a process orphaned mid-run outlived the run");
}

/// A mode change that arrives while a model is being chosen ends the run
/// before the task is sent.
#[tokio::test]
async fn test_a_mode_change_while_choosing_a_model_ends_the_run() {
    let (state, tmp) = fresh();
    let (dir, home, pins) = fake_codex_install(tmp.path());
    let base = codex_agent(&state, tmp.path(), &dir, &home, "modelswitch");
    let mut config = base.config.clone();
    config["model"] = json!("some-model");
    let agent = state
        .store
        .save_agent(
            &owner(),
            Some(&base.id),
            &hearthloom_core::store::AgentIn {
                name: base.name.clone(),
                harness: "codex".into(),
                config,
                enabled: Some(true),
            },
        )
        .unwrap();
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let err = acp::run(&state, &agent, &task, &codex_profile(pins))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("switched to"), "{err}");
    assert!(
        !tmp.path().join("work/prompted").exists(),
        "the task was sent"
    );
}

/// A call is judged by the harness its run STARTED on: switching the agent
/// to another harness mid-run changes nothing for the run going on.
#[test]
fn test_a_running_call_is_judged_by_the_harness_it_started_on() {
    let (state, tmp) = fresh();
    let (dir, home, _) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "plain");
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "codex", None, None)
        .unwrap();
    state
        .store
        .save_agent(
            &owner(),
            Some(&agent.id),
            &hearthloom_core::store::AgentIn {
                name: agent.name.clone(),
                harness: "antigravity".into(),
                config: agent.config.clone(),
                enabled: Some(true),
            },
        )
        .unwrap();
    let task = state.store.agent_task(&task.id).unwrap().unwrap();
    let judged = acp::judge(&state, &task, "acp:execute:shell", &json!({})).expect("judged");
    assert_eq!(judged.classes, vec!["other"]);
    // and a widening request is refused whatever its title says around it
    assert!(
        acp::judge_with(&acp::CODEX, "other", "Request_permissions_for_sandbox")
            .and_then(|j| j.refuse)
            .is_some()
    );
}

/// A form save that doesn't name a program path keeps the one held.
#[test]
fn test_a_save_keeps_paths_it_doesnt_name() {
    let (state, tmp) = fresh();
    let (dir, home, _) = fake_codex_install(tmp.path());
    let agent = codex_agent(&state, tmp.path(), &dir, &home, "plain");
    let save = |config: serde_json::Value| {
        state
            .store
            .save_agent(
                &owner(),
                Some(&agent.id),
                &hearthloom_core::store::AgentIn {
                    name: agent.name.clone(),
                    harness: "codex".into(),
                    config,
                    enabled: Some(true),
                },
            )
            .unwrap()
    };
    let kept = save(json!({"workdir": agent.config["workdir"]}));
    assert_eq!(kept.config["adapter_dir"], agent.config["adapter_dir"]);
    assert_eq!(kept.config["node_path"], json!("/bin/sh"));
    let cleared = save(json!({"workdir": agent.config["workdir"], "node_path": ""}));
    assert_eq!(cleared.config["node_path"].as_str().unwrap_or(""), "");
}
