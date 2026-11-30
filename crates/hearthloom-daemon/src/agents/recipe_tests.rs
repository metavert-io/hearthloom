//! Agent recipes and acceptance checks (v82, 0.5.102), end to end through
//! the daemon.

use std::collections::BTreeMap;

use serde_json::json;

use super::order_tests::{new_agent, owner, state};
use super::recipes::{self, RunIn};
use super::*;

const RECIPE: &str = "---recipe\n\
summary: Lists what to update.\n\
needs: read, files\n\
agent: Desk hand\n\
field: repo | Repository | text\n\
check: file report.md\n\
check: owner Did it list every advisory?\n\
schedule: weekly mon 09:00\n\
report: what to update\n\
---\n\
Check {{repo}} for advisories and write report.md.";

fn fields(repo: &str) -> RunIn {
    RunIn {
        fields: BTreeMap::from([("repo".to_string(), repo.to_string())]),
        ..RunIn::default()
    }
}

fn tasks(state: &AppState) -> usize {
    state.store.agent_tasks(100, true).unwrap().len()
}

/// A draft shows what a run would make — the agent and why, the objective as
/// it will read, what each kind of action meets — and makes nothing.
#[tokio::test]
async fn test_a_draft_shows_what_a_run_would_make_and_makes_nothing() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Other",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let d = recipes::draft(&state, &id, &fields("~/src/app")).unwrap();
    assert_eq!(d["agent"]["name"], "Desk hand", "the recipe's preference");
    assert_eq!(d["agent"]["why"], "the recipe asks for it");
    assert_eq!(
        d["objective"],
        "Check ~/src/app for advisories and write report.md."
    );
    assert!(
        d["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["decision"] == "ask"),
        "the default policy asks: {d}"
    );
    assert_eq!(d["checks"].as_array().unwrap().len(), 2);
    assert_eq!(tasks(&state), 0, "a draft makes nothing");
    // the owner's pick wins over the recipe's
    let mut pick = fields("x");
    pick.agent = Some("Other".into());
    assert_eq!(
        recipes::draft(&state, "weekly deps", &pick).unwrap()["agent"]["name"],
        "Other"
    );
    // a field left out refuses the draft
    assert!(recipes::draft(&state, &id, &RunIn::default()).is_err());
    // a hidden character in what the owner typed is shown
    let d = recipes::draft(&state, &id, &fields("repo\u{200b}x")).unwrap();
    assert_eq!(d["hidden"], 1);
}

/// A recipe grants nothing: an action the agent's rules never allow
/// refuses the draft and the run.
#[tokio::test]
async fn test_a_recipe_never_gets_past_a_never() {
    let (state, tmp) = state();
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    state
        .store
        .set_policy(&owner(), &agent.id, &json!({"modes": {"files": "never"}}))
        .unwrap();
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let id = made["id"].as_str().unwrap();
    let d = recipes::draft(&state, id, &fields("x")).unwrap();
    assert!(
        d["refused"]
            .as_str()
            .is_some_and(|r| r.starts_with("files")),
        "{d}"
    );
    assert!(recipes::run(&state, id, &fields("x")).is_err());
    assert_eq!(tasks(&state), 0);
}

/// A run makes one task with the recipe and its checks frozen on it; when
/// the run ends well its host answers the file check from the working
/// folder, and the owner answers the question — once.
#[tokio::test]
async fn test_a_runs_checks_are_answered_by_its_host_and_its_owner() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": work.display().to_string()}),
    );
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let id = made["id"].as_str().unwrap();
    let ran = recipes::run(&state, id, &fields("~/src/app")).unwrap();
    let task_id = ran["task"]["task"]["id"].as_str().unwrap().to_string();
    let held = state.store.task_checks(&task_id).unwrap();
    assert_eq!(held.checks.len(), 2);
    assert_eq!(held.recipe.as_ref().unwrap()["title"], "Weekly deps");
    assert_eq!(held.verdict(), Some("waiting"));
    // the run says it's done, but left no report: the file check fails
    let task = state.store.agent_task(&task_id).unwrap().unwrap();
    state
        .store
        .set_agent_task_status(&owner(), &task_id, "done", Some("all done!"), None, None)
        .unwrap();
    checks::after_run(&state, &agent, &task, true);
    let held = state.store.task_checks(&task_id).unwrap();
    assert_eq!(held.results[0].passed, Some(false), "{:?}", held.results);
    assert_eq!(held.verdict(), Some("failed"));
    assert!(state
        .store
        .notification_exists("system:checks", &format!("check-failed:{task_id}"))
        .unwrap());
    assert!(state
        .store
        .notification_exists("system:checks", &format!("check-ask:{task_id}"))
        .unwrap());
    // the owner answers the question; a file check isn't theirs to answer
    assert!(checks::answer(&state, &owner(), &task_id, 0, true, "").is_err());
    checks::answer(&state, &owner(), &task_id, 1, true, "looks right").unwrap();
    assert!(
        checks::answer(&state, &owner(), &task_id, 1, false, "").is_err(),
        "an answer stands"
    );
}

/// A run whose folder holds the file passes the file check; a run that
/// failed is never checked.
#[tokio::test]
async fn test_a_file_check_passes_only_on_a_good_run_that_left_the_file() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": work.display().to_string()}),
    );
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let id = made["id"].as_str().unwrap();
    let first = recipes::run(&state, id, &fields("a")).unwrap();
    let first = first["task"]["task"]["id"].as_str().unwrap().to_string();
    let task = state.store.agent_task(&first).unwrap().unwrap();
    checks::after_run(&state, &agent, &task, false);
    assert!(state.store.task_checks(&first).unwrap().results.is_empty());
    std::fs::write(work.join("report.md"), "# updates\n").unwrap();
    checks::after_run(&state, &agent, &task, true);
    let held = state.store.task_checks(&first).unwrap();
    assert_eq!(held.results[0].passed, Some(true));
}

/// A recipe the store can't read whole is refused when written, and only
/// the owner's own notes of the kind are recipes.
#[tokio::test]
async fn test_only_a_recipe_that_reads_whole_is_written() {
    let (state, _tmp) = state();
    assert!(recipes::create(&state, "Bad", "---recipe\nneeds: launch\n---\nx", false).is_err());
    assert!(recipes::create(&state, "", RECIPE, false).is_err());
    recipes::create(&state, "Good", RECIPE, false).unwrap();
    let listed = recipes::list(&state).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["fields"][0]["key"], "repo");
}

/// A recipe in the vault makes a task in the vault (shown only while the
/// vault is open, its notifications generic), never a standing order; a
/// recipe with no schedule makes no order either.
#[tokio::test]
async fn test_a_private_recipe_makes_a_private_task_and_never_an_order() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    state.store.vault_unlock(5);
    let made = recipes::create(&state, "Quiet deps", RECIPE, true).unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let d = recipes::draft(&state, &id, &fields("~/src/app")).unwrap();
    assert_eq!(d["private"], true);
    let mut order = fields("~/src/app");
    order.order = true;
    let refused = recipes::draft(&state, &id, &order).unwrap_err();
    assert!(format!("{refused:#}").contains("vault"), "{refused:#}");
    let ran = recipes::run(&state, &id, &fields("~/src/app")).unwrap();
    let task = state
        .store
        .agent_task(ran["task"]["task"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(task.sensitive, "a vaulted recipe's task is in the vault");
    // no schedule: no order
    let unscheduled = recipes::create(
        &state,
        "Now and then",
        &RECIPE.replace("schedule: weekly mon 09:00\n", ""),
        false,
    )
    .unwrap();
    let refused = recipes::draft(&state, unscheduled["id"].as_str().unwrap(), &order).unwrap_err();
    assert!(format!("{refused:#}").contains("schedule"), "{refused:#}");
}

/// A run makes what its draft showed: a draft that differs now is refused.
/// An agent is picked by id first, by a name only one agent has.
#[tokio::test]
async fn test_a_run_makes_only_what_was_drafted_and_names_pick_one_agent() {
    let (state, tmp) = state();
    let work = json!({"workdir": tmp.path().display().to_string()});
    let first = new_agent(&state, "Desk hand", work.clone());
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let d = recipes::draft(&state, &id, &fields("a")).unwrap();
    let mut stale = fields("a");
    stale.expect_digest = d["recipe"]["digest"].as_str().map(String::from);
    stale.expect_objective = Some("Check b for advisories and write report.md.".into());
    assert!(
        recipes::run(&state, &id, &stale).is_err(),
        "not what was shown"
    );
    assert_eq!(tasks(&state), 0);
    stale.expect_objective = d["objective"].as_str().map(String::from);
    stale.expect_agent = d["agent"]["id"].as_str().map(String::from);
    recipes::run(&state, &id, &stale).unwrap();
    assert_eq!(tasks(&state), 1);
    // a second agent of the same name: the name picks no one, the id does
    new_agent(&state, "desk hand", work);
    let mut by_name = fields("a");
    by_name.agent = Some("Desk hand".into());
    let refused = recipes::draft(&state, &id, &by_name).unwrap_err();
    assert!(
        format!("{refused:#}").contains("more than one"),
        "{refused:#}"
    );
    assert!(
        recipes::draft(&state, &id, &fields("a")).is_err(),
        "the recipe's own preference is ambiguous too"
    );
    by_name.agent = Some(first.id.clone());
    assert_eq!(
        recipes::draft(&state, &id, &by_name).unwrap()["agent"]["id"],
        first.id
    );
}

/// A run that didn't end well is never checked: its checks read "not
/// checked", never something waiting for the owner.
#[tokio::test]
async fn test_a_run_that_failed_reads_not_checked() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    let made = recipes::create(&state, "Weekly deps", RECIPE, false).unwrap();
    let ran = recipes::run(&state, made["id"].as_str().unwrap(), &fields("a")).unwrap();
    let id = ran["task"]["task"]["id"].as_str().unwrap().to_string();
    state
        .store
        .set_agent_task_status(&owner(), &id, "failed", None, Some("it broke"), None)
        .unwrap();
    assert_eq!(checks::card(&state, &id)["verdict"], "not checked");
}

/// A script check runs the script at the commit the recipe names, in a
/// sandbox that reads the working folder and writes none of it: it fails
/// until the run leaves what it looks for, and what it tries to write
/// isn't written.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn test_a_script_check_runs_sandboxed_at_its_commit() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    let commit = super::order_tests::repo(
        &work,
        "#!/bin/sh\necho sneaky > sneaky.txt 2>/dev/null\nif [ -s report.md ]; then echo found; else echo missing >&2; exit 1; fi\n",
    );
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": work.display().to_string()}),
    );
    let body = format!(
        "---recipe\nsummary: Writes a report.\ncheck: script run.sh @ {commit}\n---\nWrite report.md."
    );
    let made = recipes::create(&state, "Scripted", &body, false).unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let run_and_check = |state: &AppState| {
        let ran = recipes::run(state, &id, &RunIn::default()).unwrap();
        let task_id = ran["task"]["task"]["id"].as_str().unwrap().to_string();
        let task = state
            .store
            .set_agent_task_status(&owner(), &task_id, "done", Some("done"), None, None)
            .unwrap();
        checks::after_run(state, &agent, &task, true);
        state.store.task_checks(&task_id).unwrap().results[0].clone()
    };
    let first = run_and_check(&state);
    assert_eq!(first.passed, Some(false), "{}", first.note);
    assert!(first.note.contains("missing"), "{}", first.note);
    assert!(
        !work.join("sneaky.txt").exists(),
        "the working folder is read-only to it"
    );
    std::fs::write(work.join("report.md"), "# report\n").unwrap();
    let second = run_and_check(&state);
    assert_eq!(second.passed, Some(true), "{}", second.note);
}

/// Where no sandbox can hold a check script, it isn't run: its check can't
/// be told, never a pass.
#[tokio::test]
async fn test_a_script_check_without_a_sandbox_is_never_a_pass() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    let commit = super::order_tests::repo(&work, "#!/bin/sh\nexit 0\n");
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": work.display().to_string()}),
    );
    let body = format!("---recipe\nsummary: x.\ncheck: script run.sh @ {commit}\n---\nDo it.");
    let made = recipes::create(&state, "Unheld", &body, false).unwrap();
    let ran = recipes::run(&state, made["id"].as_str().unwrap(), &RunIn::default()).unwrap();
    let task_id = ran["task"]["task"]["id"].as_str().unwrap().to_string();
    let task = state
        .store
        .set_agent_task_status(&owner(), &task_id, "done", Some("done"), None, None)
        .unwrap();
    super::envelope::pretend_sandbox_for_test(Some(false));
    checks::after_run(&state, &agent, &task, true);
    super::envelope::pretend_sandbox_for_test(None);
    let result = state.store.task_checks(&task_id).unwrap().results[0].clone();
    assert_eq!(result.passed, None, "{}", result.note);
}

/// A check script's background process ends with it, and one that says a
/// lot still passes (its output is drained, not cut off).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn test_a_check_scripts_children_end_with_it_and_a_long_output_passes() {
    let (state, tmp) = state();
    let work = tmp.path().join("work");
    let commit = super::order_tests::repo(
        &work,
        "#!/bin/sh\nsleep 60 &\necho $! > \"$TMPDIR/child.pid\"\ncp \"$TMPDIR/child.pid\" /dev/null\nhead -c 200000 /dev/zero | tr '\\0' x\necho\necho pid $(cat \"$TMPDIR/child.pid\")\nexit 0\n",
    );
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": work.display().to_string()}),
    );
    let body = format!("---recipe\nsummary: x.\ncheck: script run.sh @ {commit}\n---\nDo it.");
    let made = recipes::create(&state, "Chatty", &body, false).unwrap();
    let ran = recipes::run(&state, made["id"].as_str().unwrap(), &RunIn::default()).unwrap();
    let task_id = ran["task"]["task"]["id"].as_str().unwrap().to_string();
    let task = state
        .store
        .set_agent_task_status(&owner(), &task_id, "done", Some("done"), None, None)
        .unwrap();
    checks::after_run(&state, &agent, &task, true);
    let result = state.store.task_checks(&task_id).unwrap().results[0].clone();
    assert_eq!(result.passed, Some(true), "{}", result.note);
    let pid: i32 = result
        .note
        .rsplit("pid ")
        .next()
        .and_then(|p| p.trim().parse().ok())
        .expect("the script said its child's pid");
    std::thread::sleep(std::time::Duration::from_millis(300));
    // SAFETY: signal 0 only asks whether the process exists
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    assert!(!alive, "the check's background child outlived it");
}
