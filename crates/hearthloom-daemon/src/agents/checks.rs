//! Acceptance checks on a run (v82, 0.5.102; core `store/checks.rs` holds
//! them). When a run of a task with checks ends well, its host answers the
//! file checks — the file is in the run's working folder and isn't empty —
//! and asks the owner the owner checks; a run that failed is not checked.
//! What a run says about itself never answers a check. A failed check
//! tells the owner (and escalates a standing order like a failed run); a
//! check that can't be told here (a fetch task, whose folder is gone; a
//! harness with no folder on this node) says so and counts as neither.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hearthloom_core::recipe::Check;
use hearthloom_core::store::{Actor, AgentRow, AgentTaskRow, TaskChecks};

use crate::AppState;

const ACTOR: &str = "system:checks";

/// How long a file check may take: the path is the recipe's, and a folder
/// can sit on a mount that never answers — read off the runtime, given this
/// long (the `mount_alive` pattern).
const FILE_CHECK_WAIT: Duration = Duration::from_secs(2);

/// Is `path` a non-empty file inside `folder`, links resolved (a link out of
/// the folder doesn't count)? None when it can't be told in time.
fn file_present(folder: &Path, path: &str) -> Option<Result<(), String>> {
    let (folder, path) = (folder.to_path_buf(), path.to_string());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let answer = (|| {
            let root = std::fs::canonicalize(&folder)
                .map_err(|_| format!("its working folder {} isn't there", folder.display()))?;
            let at = std::fs::canonicalize(root.join(&path))
                .map_err(|_| format!("{path} isn't there"))?;
            if !at.starts_with(&root) {
                return Err(format!("{path} leads out of the working folder"));
            }
            let meta = std::fs::metadata(&at).map_err(|_| format!("{path} can't be read"))?;
            if !meta.is_file() {
                return Err(format!("{path} isn't a file"));
            }
            if meta.len() == 0 {
                return Err(format!("{path} is empty"));
            }
            Ok(())
        })();
        let _ = tx.send(answer);
    });
    rx.recv_timeout(FILE_CHECK_WAIT).ok()
}

/// Where a run of this task left its files, if anywhere on this node.
fn run_folder(agent: &AgentRow, task: &AgentTaskRow) -> Result<PathBuf, &'static str> {
    if task.preset.as_deref() == Some(hearthloom_core::store::PRESET_FETCH) {
        return Err("a fetch task's folder is removed when its run ends");
    }
    let procedure = task.preset.as_deref() == Some(hearthloom_core::store::PRESET_PROCEDURE);
    if !procedure && !super::has_envelope(agent) {
        return Err("this harness keeps no working folder on this node");
    }
    super::workdir(&agent.config).ok_or("the agent has no working folder set")
}

/// Answer a finished run's checks (its host calls this as the run ends).
pub fn after_run(state: &AppState, agent: &AgentRow, task: &AgentTaskRow, ok: bool) {
    if !ok {
        return;
    }
    let Ok(held) = state.store.task_checks(&task.id) else {
        return;
    };
    if held.checks.is_empty() {
        return;
    }
    let actor = Actor::new(ACTOR);
    let folder = run_folder(agent, task);
    let mut failed = Vec::new();
    let mut asks = Vec::new();
    for (index, check) in held.checks.iter().enumerate() {
        if held.results.iter().any(|r| r.index == index) {
            continue;
        }
        match check {
            Check::File { path } => {
                let (passed, note) = match &folder {
                    Err(why) => (None, (*why).to_string()),
                    Ok(dir) => match file_present(dir, path) {
                        None => (None, format!("{path} couldn't be read in time")),
                        Some(Ok(())) => (Some(true), format!("{path} is there")),
                        Some(Err(why)) => (Some(false), why),
                    },
                };
                if passed == Some(false) {
                    failed.push(note.clone());
                }
                let _ = state
                    .store
                    .answer_task_check(&actor, &task.id, index, passed, &note);
            }
            Check::Owner { question } => asks.push(question.clone()),
        }
    }
    if !asks.is_empty() {
        let _ = state.store.notify(
            &actor,
            ACTOR,
            "info",
            &format!("Check {}'s work", agent.name),
            &asks.join(" · "),
            Some(("#/agents", Some("answer"))),
            Some(&format!("check-ask:{}", task.id)),
        );
    }
    if !failed.is_empty() {
        tell_failed(state, agent, task, &failed.join("; "));
    }
    crate::bus::touch(state, "operational.changed");
}

/// A check failed: the owner hears once per task, and a standing order's
/// run escalates as a failed run does.
fn tell_failed(state: &AppState, agent: &AgentRow, task: &AgentTaskRow, why: &str) {
    let actor = Actor::new(ACTOR);
    let _ = state.store.notify(
        &actor,
        ACTOR,
        "warn",
        &format!("{}'s run failed a check", agent.name),
        why,
        Some(("#/agents", Some("see it"))),
        Some(&format!("check-failed:{}", task.id)),
    );
    if let Some(order) = task
        .order_id
        .as_deref()
        .and_then(|id| state.store.order(id).ok().flatten())
    {
        super::orders::escalate(state, &order, "check", why);
    }
    crate::bus::touch(state, "notification.created");
}

/// The owner answers one of a task's owner checks (any node: the answer
/// syncs and merges). A no tells the owner's other nodes nothing new, but
/// escalates a standing order's run like a failed check.
pub fn answer(
    state: &AppState,
    actor: &Actor,
    task_id: &str,
    index: usize,
    passed: bool,
    note: &str,
) -> anyhow::Result<TaskChecks> {
    let held = state.store.task_checks(task_id)?;
    match held.checks.get(index) {
        Some(Check::Owner { .. }) => {}
        Some(_) => anyhow::bail!("that check is answered by its run, not by hand"),
        None => anyhow::bail!("that task has no such check"),
    }
    let task = state
        .store
        .agent_task(task_id)?
        .ok_or_else(|| anyhow::anyhow!("no such task"))?;
    if !["done", "failed", "cancelled", "refused"].contains(&task.status.as_str()) {
        anyhow::bail!("the task hasn't ended yet");
    }
    let now = state
        .store
        .answer_task_check(actor, task_id, index, Some(passed), note)?;
    if !passed {
        if let Some(order) = task
            .order_id
            .as_deref()
            .and_then(|id| state.store.order(id).ok().flatten())
        {
            super::orders::escalate(
                state,
                &order,
                "check",
                "you answered no to one of its checks",
            );
        }
    }
    crate::bus::touch(state, "operational.changed");
    Ok(now)
}

/// A task's checks for its card: each check, its answer, and the verdict.
pub fn card(state: &AppState, task_id: &str) -> serde_json::Value {
    let Ok(held) = state.store.task_checks(task_id) else {
        return serde_json::Value::Null;
    };
    if held.checks.is_empty() && held.recipe.is_none() {
        return serde_json::Value::Null;
    }
    let items: Vec<serde_json::Value> = held
        .checks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let r = held.results.iter().find(|r| r.index == i);
            serde_json::json!({
                "index": i,
                "check": c,
                "passed": r.and_then(|r| r.passed),
                "answered": r.is_some(),
                "note": r.map(|r| r.note.as_str()),
                "by": r.map(|r| r.by.as_str()),
            })
        })
        .collect();
    serde_json::json!({
        "recipe": held.recipe,
        "checks": items,
        "verdict": held.verdict(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_file_check_needs_a_real_file_inside_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("work");
        std::fs::create_dir_all(dir.join("reports")).unwrap();
        std::fs::write(dir.join("reports/deps.md"), "# deps\n").unwrap();
        std::fs::write(dir.join("empty.md"), "").unwrap();
        std::fs::write(tmp.path().join("outside.md"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.path().join("outside.md"), dir.join("link.md")).unwrap();
        assert_eq!(file_present(&dir, "reports/deps.md"), Some(Ok(())));
        assert!(matches!(file_present(&dir, "empty.md"), Some(Err(_))));
        assert!(matches!(file_present(&dir, "missing.md"), Some(Err(_))));
        assert!(matches!(file_present(&dir, "reports"), Some(Err(_))));
        #[cfg(unix)]
        assert!(matches!(file_present(&dir, "link.md"), Some(Err(_))));
    }
}
