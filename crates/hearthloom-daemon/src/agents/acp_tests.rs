//! The ACP bridge (0.5.102, agents/acp.rs) against a stand-in ACP agent:
//! every permission it asks for is decided by Hearthloom and answered with
//! its own once-only option; its reply becomes the task's result; a stop
//! ends it; its task is tainted from the start (it acts unseen too). And
//! what a profile can ask for beside that (`held`: made for Codex, which
//! codex_tests.rs has now): a required mode, folder entries that refuse a
//! run, a command's approval decided as `other`, a whole-turn permission
//! request refused. Nothing a harness started outlives the run.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::acp;
use super::order_tests::{owner, state, with_the_owner};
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
      file=x.txt
      if [ "$mode" = "linked" ]; then file=link/x.txt; fi
      printf '"params":{"sessionId":"s1","toolCall":{"toolCallId":"c1","name":"write_file","kind":"edit","rawInput":{"Path":"'"$file"'"}},"options":[{"optionId":"always","name":"Always","kind":"allow_always"},{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}\n'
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
        launch: Some(acp::Launch {
            program,
            args: mode,
            path_key: "agy_path",
        }),
        required_mode: None,
        refused_entries: &[],
        unsandboxed_kinds: &[],
        unsandboxed_note: "",
        refused_tools: &[],
        refused_args: &[],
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

/// One whose envelope is saved: until then all it does asks the owner
/// (`asks_until_set`), whatever its rules.
fn agent_with(state: &AppState, root: &Path, script: &Path) -> AgentRow {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let agent = agent_on(
        state,
        "antigravity",
        json!({"workdir": work.display().to_string(), "agy_path": script.display().to_string()}),
    );
    state
        .store
        .set_agent_envelope(&owner(), &agent.id, Some(&json!({"network": "none"})))
        .unwrap()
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

/// A command that asks to leave Antigravity's sandbox is refused whatever the
/// policy says, wherever the switch is; one that says it stays is decided as
/// any other.
#[test]
fn test_a_command_never_leaves_antigravitys_sandbox() {
    let (state, tmp) = fresh();
    let agent = agent_with(&state, tmp.path(), &tmp.path().join("agy"));
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    acp::judged_by_for_test(&task.id, &acp::ANTIGRAVITY);
    let refused = |call: serde_json::Value| {
        let (tool, input) = acp::decided_as(&call, false);
        acp::judge(&state, &task, &tool, &input).and_then(|j| j.refuse)
    };
    let run = |args: serde_json::Value| json!({"name": "run_command", "args": args});
    for args in [
        json!({"BypassSandbox": true, "CommandLine": "ls"}),
        json!({"bypass_sandbox": "yes", "CommandLine": "ls"}),
        json!({"CommandLine": "ls", "options": [{"BypassSandbox": 1}]}),
    ] {
        let why = refused(run(args.clone())).unwrap_or_else(|| panic!("let through: {args}"));
        assert!(why.contains("outside its sandbox"), "{why}");
    }
    // one that gives its files too carries the switch in the card's fields
    assert!(refused(json!({"kind": "edit", "name": "run_command",
        "locations": [{"path": tmp.path().join("work/a").display().to_string()}],
        "args": {"BypassSandbox": true, "CommandLine": "ls"}}))
    .is_some_and(|why| why.contains("outside its sandbox")));
    for args in [
        json!({"CommandLine": "echo BypassSandbox"}),
        json!({"BypassSandbox": false, "CommandLine": "ls"}),
        json!({"BypassSandbox": null, "CommandLine": "ls"}),
    ] {
        assert_eq!(refused(run(args)), None);
    }
}

/// A call that changes files says which, wherever the agent put the path,
/// and shows each change in a field of its own.
#[test]
fn test_an_edit_says_which_file_and_what_changes() {
    let files = |call: serde_json::Value| acp::decided_as(&call, false).1[stdio::FILES].clone();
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
    assert_eq!(input[stdio::FILES], json!(["/w/a.txt", "/w/.git/hooks/x"]));
    assert_eq!(input["change 1, before"], "a");
    assert_eq!(input["change 1, after"], "b");
    // a change whose diff it left out can't be told; nor can one of a call
    // never seen, or ended
    let two = json!({"toolCallId": "c1", "kind": "edit", "locations": ["/w/a", "/w/b"]});
    let (_, input) = acp::decided_as(&calls.with(&two), true);
    assert!(input[stdio::FILES]
        .as_array()
        .unwrap()
        .contains(&json!(null)));
    calls.note(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1",
        "status": "completed"}),
    );
    let (_, input) = acp::decided_as(&calls.with(&request), true);
    assert_eq!(input[stdio::FILES], json!(["/w/a.txt", null]));
    // an update adds to what was said; a kind given only before counts
    calls.note(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "kind": "delete"}));
    calls.note(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c2",
        "locations": [{"path": "/w/x"}]}),
    );
    let (name, input) = acp::decided_as(&calls.with(&json!({"toolCallId": "c2"})), false);
    assert_eq!(name, "acp:delete:tool");
    assert_eq!(input[stdio::FILES], json!(["/w/x"]));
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

/// An edit is held to where the run's folder led when it was started: a link
/// to it changed since brings nothing else inside it. One whose way can't be
/// told starts no run.
#[test]
fn test_a_changed_link_to_the_runs_folder_opens_nothing_to_an_edit() {
    use std::os::unix::fs::symlink;
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    let task = running_task(&state, &agent);
    let there = tempfile::tempdir().unwrap();
    let at = |p: &str| there.path().join(p);
    for dir in ["run", "away"] {
        std::fs::create_dir_all(at(dir)).unwrap();
    }
    let here = at("here");
    symlink("nowhere", &here).unwrap();
    assert!(acp::started_in(&task.id, &here).is_none());
    let point = |to: &Path| {
        std::fs::remove_file(&here).unwrap();
        symlink(to, &here).unwrap();
    };
    point(&at("run"));
    let _run = acp::started_in(&task.id, &here).unwrap();
    let judged = |file: PathBuf| {
        let call = json!({"kind": "edit", "locations": [file]});
        let (tool, input) = acp::decided_as(&call, false);
        super::envelope::judge(&state, &task, &tool, &input)
    };
    assert_eq!(judged(here.join("x")).classes, ["files"]);
    point(&at("away"));
    assert_eq!(judged(here.join("x")).classes, ["other", "files"]);
    for inside in [PathBuf::from("x"), at("run/x")] {
        assert_eq!(judged(inside).classes, ["files"]);
    }
    point(state.home.root());
    let why = judged(here.join("x")).refuse.unwrap();
    assert!(why.contains("Hearthloom's own data"), "{why}");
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

/// A new state and its folder (a test can make several, one after another).
fn fresh() -> (AppState, tempfile::TempDir) {
    state()
}

/// A stand-in for an ACP harness its profile holds to more (`held`). What it
/// does is read from `mode.txt` in the working folder: `nomode`/`agent` open
/// a session without the read-only mode, `switch` leaves it mid-turn,
/// `execute` asks to run a command outside its sandbox, `permissions` asks
/// for whole-turn permissions, `orphan` starts a process in a session of its
/// own and ends its turn (`hold`: goes on with it). It writes its environment to `env.txt` and
/// `prompted` when the task reaches it.
const FAKE_HELD: &str = r##"#!/bin/sh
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
        orphan|hold)
          /usr/bin/perl -e 'use POSIX (); POSIX::setsid() or die; exec "sleep", "30"' >/dev/null 2>&1 </dev/null &
          echo $! > orphan.pid
          if [ "$mode" = hold ]; then sleep 30; fi
          sleep 1
          chunk "started"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
        *)
          chunk "hello from the stand-in"
          printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
      esac ;;
  esac
done
"##;

/// A profile that holds its harness to more than Antigravity's.
static HELD: acp::Profile = acp::Profile {
    label: "the held stand-in",
    launch: Some(acp::Launch {
        program: "fake-held.sh",
        args: &[],
        path_key: "agy_path",
    }),
    required_mode: Some("read-only"),
    refused_entries: &[".codex"],
    unsandboxed_kinds: &["execute"],
    unsandboxed_note: "approving this runs the command outside its sandbox",
    refused_tools: &["request_permissions"],
    refused_args: &[],
    gives_every_diff: true,
    forbidden_env: &["OPENAI_API_KEY"],
};

/// An agent on the held stand-in, its work folder set to `mode`.
fn held_agent(state: &AppState, root: &Path, mode: &str) -> AgentRow {
    use std::os::unix::fs::PermissionsExt;
    let script = root.join("fake-held.sh");
    std::fs::write(&script, FAKE_HELD).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let agent = agent_with(state, root, &script);
    std::fs::write(root.join("work/mode.txt"), mode).unwrap();
    agent
}

/// Run a task on it, judged by its profile.
async fn held_run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
) -> anyhow::Result<String> {
    acp::judged_by_for_test(&task.id, &HELD);
    acp::run(state, agent, task, &HELD).await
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
async fn test_a_profiles_required_mode_is_held() {
    for (mode, says) in [("nomode", "no mode"), ("agent", "\"agent\"")] {
        let (state, tmp) = fresh();
        let agent = held_agent(&state, tmp.path(), mode);
        everything_auto(&state, &agent);
        let task = running_task(&state, &agent);
        let err = held_run(&state, &agent, &task).await.unwrap_err();
        assert!(format!("{err}").contains(says), "{mode}: {err}");
        assert!(
            !tmp.path().join("work/prompted").exists(),
            "{mode}: the task was sent"
        );
    }
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "switch");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let started = std::time::Instant::now();
    let err = held_run(&state, &agent, &task).await.unwrap_err();
    assert!(format!("{err}").contains("switched to"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}

/// A working folder holding an entry its profile refuses — a folder, or a link to nowhere
/// (looked for without following it) — refuses the run before anything
/// starts; without it the run goes ahead.
#[tokio::test]
async fn test_a_refused_entry_in_the_folder_refuses_the_run() {
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "");
    everything_auto(&state, &agent);
    let work = tmp.path().join("work");
    std::fs::create_dir_all(work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let err = held_run(&state, &agent, &task).await.unwrap_err();
    assert!(format!("{err}").contains(".codex"), "{err}");
    assert!(!work.join("env.txt").exists(), "nothing was started");

    std::fs::remove_dir(work.join(".codex")).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let err = held_run(&state, &agent, &task).await.unwrap_err();
    assert!(
        format!("{err}").contains(".codex"),
        "a dangling link counts: {err}"
    );

    std::fs::remove_file(work.join(".codex")).unwrap();
    let task = running_task(&state, &agent);
    let out = held_run(&state, &agent, &task).await.unwrap();
    assert_eq!(out, "hello from the stand-in");
}

/// A command card is decided as `other` where approving it runs the command
/// outside the harness's sandbox — and says so; Antigravity's stays
/// `files`. A whole-turn permission request is refused before any policy,
/// even with every class on "do it".
#[tokio::test]
async fn test_unsandboxed_commands_are_other_and_turn_grants_are_refused() {
    let note = acp::judge_with(&HELD, "execute", "shell").unwrap();
    assert_eq!(note.classes, vec!["other"]);
    assert!(note.why.unwrap().contains("outside its sandbox"));
    assert!(acp::judge_with(&HELD, "edit", "apply_patch").is_none());
    assert!(acp::judge_with(&HELD, "other", "request_permissions")
        .unwrap()
        .refuse
        .is_some());
    assert!(acp::judge_with(&HELD, "other", "Request-Permissions")
        .unwrap()
        .refuse
        .is_some());

    // files on "do it", other on "never" — its command is refused
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "execute");
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto", "other": "never"}, "taint_guard": false}),
        )
        .unwrap();
    let task = running_task(&state, &agent);
    let out = held_run(&state, &agent, &task).await.unwrap();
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
        .contains("outside its sandbox"));

    // the same command from Antigravity is `files`: allowed
    let (state, tmp) = fresh();
    let script = tmp.path().join("fake-codex.sh");
    std::fs::write(&script, FAKE_HELD).unwrap();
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
    let agent = held_agent(&state, tmp.path(), "permissions");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = held_run(&state, &agent, &task).await.unwrap();
    assert_eq!(out, "permission: deny");
    let approvals = state.store.task_approvals(&task.id).unwrap();
    assert!(approvals.iter().any(|a| a["status"] == "denied"
        && a["detail"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("never grants"))));
}

/// Nothing a run started outlives it: a process the harness started in a
/// session of its own, which `kill_group`
/// misses and which is orphaned when the harness ends, dies at the run's
/// end (the end sequence, `child_env::Descendants`).
#[tokio::test]
async fn test_what_a_harness_started_dies_with_the_run() {
    if !Path::new("/usr/bin/perl").is_file() {
        eprintln!("skipped: no /usr/bin/perl to call setsid with");
        return;
    }
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "orphan");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = held_run(&state, &agent, &task).await.unwrap();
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

/// A process orphaned in the middle of a run — its parent ended while the
/// turn went on — was noted while it was a descendant, and dies with the run.
#[tokio::test]
async fn test_a_process_orphaned_mid_run_dies_with_the_run() {
    if !Path::new("/usr/bin/perl").is_file() {
        eprintln!("skipped: no /usr/bin/perl to call setsid with");
        return;
    }
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "midrun");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let out = held_run(&state, &agent, &task).await.unwrap();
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

/// An edit outside the folder is approved for the file its card names, where
/// that really is: a link changed while the owner read leads it somewhere
/// else, and it is refused.
#[tokio::test]
async fn test_an_edit_lands_where_its_card_said() {
    use std::os::unix::fs::symlink;
    let (state, tmp) = state();
    let script = fake(tmp.path());
    let agent = agent_with(&state, tmp.path(), &script);
    state
        .store
        .set_policy(
            &owner(),
            &agent.id,
            &json!({"modes": {"files": "auto", "other": "ask"}, "taint_guard": false}),
        )
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    for dir in ["first", "second"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let link = root.join("work/link");
    for moved in [false, true] {
        let _ = std::fs::remove_file(&link);
        symlink(root.join("first"), &link).unwrap();
        let task = running_task(&state, &agent);
        let yes = async {
            loop {
                let pending = state.store.pending_approvals(true).unwrap();
                if let Some(card) = pending.first() {
                    let shown = card["detail"]["harness"].as_str().unwrap();
                    let lands = root.join("first/x.txt").display().to_string();
                    assert!(
                        shown.contains(&lands),
                        "the card hides where it lands: {shown}"
                    );
                    if moved {
                        std::fs::remove_file(&link).unwrap();
                        symlink(root.join("second"), &link).unwrap();
                    }
                    let id = card["id"].as_str().unwrap();
                    decide_approval(&state, id, true, "human:test").unwrap();
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        let held = profile(&["linked"]);
        let out = with_the_owner(acp::run(&state, &agent, &task, &held), yes).await;
        let want = if moved {
            "permission: deny"
        } else {
            "permission: allow"
        };
        assert_eq!(out.unwrap(), want);
    }
}

/// A run that is dropped ends its harness and everything it started too.
#[tokio::test]
async fn test_a_dropped_run_leaves_nothing_behind() {
    let (state, tmp) = fresh();
    let agent = held_agent(&state, tmp.path(), "hold");
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let file = tmp.path().join("work/orphan.pid");
    let pid = async {
        loop {
            let said = std::fs::read_to_string(&file).unwrap_or_default();
            if let Ok(pid) = said.trim().parse::<i32>() {
                // long enough to be in a session of its own
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                return pid;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let pid = tokio::select! {
        out = held_run(&state, &agent, &task) => panic!("it ended: {out:?}"),
        pid = pid => pid,
    };
    let mut gone = false;
    for _ in 0..40 {
        // SAFETY: signal 0 only asks whether the process is there
        gone = unsafe { libc::kill(pid, 0) } != 0;
        if gone {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if !gone {
        // SAFETY: the test's own leftover process
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(gone, "what the harness started outlived the dropped run");
}

/// A mode change that arrives while a model is being chosen ends the run
/// before the task is sent.
#[tokio::test]
async fn test_a_mode_change_while_choosing_a_model_ends_the_run() {
    let (state, tmp) = fresh();
    let base = held_agent(&state, tmp.path(), "modelswitch");
    let mut config = base.config.clone();
    config["model"] = json!("some-model");
    let agent = state
        .store
        .save_agent(
            &owner(),
            Some(&base.id),
            &hearthloom_core::store::AgentIn {
                name: base.name.clone(),
                harness: "antigravity".into(),
                config,
                enabled: Some(true),
            },
        )
        .unwrap();
    everything_auto(&state, &agent);
    let task = running_task(&state, &agent);
    let err = held_run(&state, &agent, &task).await.unwrap_err();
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
    let agent = held_agent(&state, tmp.path(), "plain");
    let task = state
        .store
        .create_agent_task(&owner(), None, Some(&agent.id), "r", "b", &[], None, false)
        .unwrap();
    state
        .store
        .start_agent_task_run(&owner(), &task.id, "antigravity", None, None)
        .unwrap();
    let save = |harness: &str| {
        state
            .store
            .save_agent(
                &owner(),
                Some(&agent.id),
                &hearthloom_core::store::AgentIn {
                    name: agent.name.clone(),
                    harness: harness.into(),
                    config: agent.config.clone(),
                    enabled: Some(true),
                },
            )
            .unwrap();
        state.store.agent_task(&task.id).unwrap().unwrap()
    };
    // on a harness with no profile, its calls keep Antigravity's judgement
    let task = save("claude_code");
    assert!(acp::judge(&state, &task, "acp:execute:shell", &json!({})).is_none());
    // and a run's own profile holds whatever the agent is set to
    acp::judged_by_for_test(&task.id, &HELD);
    let judged = acp::judge(&state, &task, "acp:execute:shell", &json!({})).expect("judged");
    assert_eq!(judged.classes, vec!["other"]);
    // and a widening request is refused whatever its title says around it
    assert!(
        acp::judge_with(&HELD, "other", "Request_permissions_for_sandbox")
            .and_then(|j| j.refuse)
            .is_some()
    );
}
