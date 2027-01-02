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
/// can sit on a mount that never answers — read in a child process, given
/// this long (`child_env::run_within`, the `mount_alive` pattern: never on
/// a thread of the daemon, which a stuck read would hold for good).
const FILE_CHECK_WAIT: Duration = crate::child_env::LOOK_WAIT;

/// How much earlier than the task was made a file may be written and still
/// count as its run's: stamps have whole seconds, and a disk's clock can
/// round.
const FILE_FRESH_SLACK_SECS: i64 = 2;

/// The file check, in `/bin/sh`: `$1` the folder, `$2` the path. Prints one
/// word — `ok <mtime>` (seconds since 1970) or why not — and leaves links
/// to `realpath`, so the answer is where the path lands on the disk.
const FILE_CHECK: &str = r#"unset CDPATH
set -f
root=$(realpath -- "$1" 2>/dev/null) || { echo nofolder; exit 0; }
landed=$(realpath -- "$root/$2" 2>/dev/null) || { echo missing; exit 0; }
case $landed in "$root"/*) ;; *) echo outside; exit 0 ;; esac
[ -f "$landed" ] || { echo notfile; exit 0; }
[ -s "$landed" ] || { echo empty; exit 0; }
m=$(stat -c %Y -- "$landed" 2>/dev/null || stat -f %m -- "$landed" 2>/dev/null) || { echo unreadable; exit 0; }
echo "ok $m"
"#;

/// Is `path` a non-empty file inside `folder`, links resolved (a link out of
/// the folder doesn't count), written no earlier than `since` (seconds
/// since 1970; a file an earlier run left doesn't answer this run's
/// check)? None when it can't be told in time.
fn file_present(folder: &Path, path: &str, since: Option<i64>) -> Option<Result<(), String>> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(FILE_CHECK)
        .arg("sh")
        .arg(folder)
        .arg(path)
        .env_clear()
        .envs(crate::child_env::inherited());
    let out = crate::child_env::run_within(command, None, FILE_CHECK_WAIT).ok()?;
    if !out.status.success() {
        return None;
    }
    let said = String::from_utf8_lossy(&out.stdout);
    let mut words = said.split_whitespace();
    Some(match words.next() {
        Some("ok") => match (words.next().and_then(|m| m.parse::<i64>().ok()), since) {
            (None, _) => return None,
            (Some(m), Some(since)) if m < since - FILE_FRESH_SLACK_SECS => Err(format!(
                "{path} is there, but was written before this task was made"
            )),
            _ => Ok(()),
        },
        Some("nofolder") => Err(format!(
            "its working folder {} isn't there",
            folder.display()
        )),
        Some("missing") => Err(format!("{path} isn't there")),
        Some("outside") => Err(format!("{path} leads out of the working folder")),
        Some("notfile") => Err(format!("{path} isn't a file")),
        Some("empty") => Err(format!("{path} is empty")),
        Some("unreadable") => Err(format!("{path} can't be read")),
        _ => return None,
    })
}

/// How long a check script may run.
const SCRIPT_WAIT: Duration = Duration::from_secs(120);
/// The most of a check script's output kept (its last characters), for the
/// owner's eyes on the task's card.
const SCRIPT_NOTE_CHARS: usize = 400;

/// THE CHECK RUNNER (0.5.102): run a `script` check — the owner named the
/// commit in the recipe, which is the approval — read from git at that
/// commit (`procedure::export`, never the working tree), in the sandbox the
/// tool servers use with nothing writable but its own scratch folder: the
/// working folder read-only, the data home hidden, no network, no secrets
/// (`child_env::inherited()` only), its own session killed at every end,
/// two minutes. Exit 0 passes; anything that keeps it from running answers
/// "can't be told" (None), never a pass.
fn script_passes(
    state: &AppState,
    workdir: &Path,
    task_id: &str,
    path: &str,
    commit: &str,
) -> (Option<bool>, String) {
    if !super::envelope::sandbox_support().sandbox {
        return (
            None,
            "this machine has no sandbox to run a check script in".into(),
        );
    }
    if super::procedure::runs_as_root() {
        return (
            None,
            "Hearthloom runs as root here, so no check script runs".into(),
        );
    }
    // a run folder like a procedure's: no other run's write tool or sandbox
    // reaches it (`envelope::run_folders`)
    let scratch = super::envelope::run_folders(state)
        .join(format!("check-{task_id}-{}", uuid::Uuid::new_v4().simple()));
    if std::fs::create_dir_all(&scratch).is_err() {
        return (None, "its scratch folder couldn't be made".into());
    }
    let answer = (|| {
        let procedure = super::procedure::Procedure {
            path: path.to_string(),
            commit: Some(commit.to_string()),
            approved_at: None,
            timeout_secs: SCRIPT_WAIT.as_secs(),
        };
        let export_to = scratch.join("export");
        std::fs::create_dir_all(&export_to)
            .map_err(|_| "its export folder couldn't be made".to_string())?;
        let exported =
            super::procedure::export(workdir, &procedure, &export_to).map_err(|why| {
                format!(
                    "{path} couldn't be read at {}: {why}",
                    commit.chars().take(12).collect::<String>()
                )
            })?;
        let tmp = scratch.join("tmp");
        std::fs::create_dir_all(&tmp)
            .map_err(|_| "its temp folder couldn't be made".to_string())?;
        let named = |p: &Path| {
            p.canonicalize()
                .ok()
                .and_then(|r| r.to_str().map(String::from))
                .filter(|t| !t.contains(['"', '\\', '\n', '\0']))
                .ok_or_else(|| "a folder can't be named to the sandbox".to_string())
        };
        let (home, scratch_s) = (named(state.home.root())?, named(&scratch)?);
        let mut command = if cfg!(target_os = "macos") {
            let mut c = std::process::Command::new("/usr/bin/sandbox-exec");
            c.arg("-p")
                .arg(super::tools::seatbelt_profile(
                    &home, &scratch_s, None, false,
                ))
                .arg(&exported.script);
            c
        } else {
            let mut c = std::process::Command::new("bwrap");
            c.args(super::tools::bwrap_args(&home, &scratch_s, None, false))
                .arg("--")
                .arg(&exported.script);
            c
        };
        command
            .current_dir(workdir)
            .env_clear()
            .envs(crate::child_env::inherited())
            .env("HEARTHLOOM_WORKDIR", workdir)
            .env("TMPDIR", &tmp)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: between fork and exec; `setsid` is async-signal-safe —
            // the script leads a group of its own, killed at every end
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("{path} couldn't start ({e})"))?;
        // read to the end, keeping only the last 64 KB: a pipe closed early
        // would kill a script that says more (SIGPIPE) and fail a pass
        let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut kept: Vec<u8> = Vec::new();
                if let Some(mut p) = pipe {
                    let mut chunk = [0u8; 8192];
                    loop {
                        match std::io::Read::read(&mut p, &mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                kept.extend_from_slice(&chunk[..n]);
                                if kept.len() > 64 * 1024 {
                                    let cut = kept.len() - 64 * 1024;
                                    kept.drain(..cut);
                                }
                            }
                        }
                    }
                }
                let _ = tx.send(kept);
            });
            rx
        };
        let out = read(
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        );
        let err = read(
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        );
        // its end is seen WITHOUT reaping it (`ended_unreaped`), so its
        // group can still be killed — everything it started ends with it —
        // and only then is it reaped
        let pid = child.id();
        let deadline = std::time::Instant::now() + SCRIPT_WAIT;
        let ended = loop {
            match crate::child_env::ended_unreaped(Some(pid)) {
                Ok(true) => break true,
                Ok(false) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => break false,
            }
        };
        crate::child_env::kill_group(Some(pid));
        let _ = child.kill();
        // reaped within a few seconds, or left: a script stuck on a mount
        // that never answers may not die at once, and nothing waits on it
        let reap_by = std::time::Instant::now() + Duration::from_secs(5);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if std::time::Instant::now() < reap_by => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => break None,
            }
        };
        let status = if ended { status } else { None };
        let mut said = out.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
        said.extend(err.recv_timeout(Duration::from_secs(2)).unwrap_or_default());
        let said = String::from_utf8_lossy(&said);
        let tail: String = {
            let chars: Vec<char> = said.trim().chars().collect();
            chars[chars.len().saturating_sub(SCRIPT_NOTE_CHARS)..]
                .iter()
                .collect()
        };
        let tail = hearthloom_core::unseen::reveal(&tail);
        Ok(match status {
            None => (
                None,
                format!("{path} ran past {}s and was stopped", SCRIPT_WAIT.as_secs()),
            ),
            Some(s) if s.success() => (
                Some(true),
                format!(
                    "{path} passed{}",
                    if tail.is_empty() {
                        String::new()
                    } else {
                        format!(": {tail}")
                    }
                ),
            ),
            Some(s) => (
                Some(false),
                format!(
                    "{path} failed ({}){}",
                    s.code().map_or("killed".into(), |c| format!("exit {c}")),
                    if tail.is_empty() {
                        String::new()
                    } else {
                        format!(": {tail}")
                    }
                ),
            ),
        })
    })();
    super::procedure::remove_run_dir(&scratch);
    match answer {
        Ok(a) => a,
        Err(why) => (None, why),
    }
}

/// When a task was made, in seconds since 1970 (None when it can't be read).
/// From when a file counts as this run's: when the run started here (the
/// host's own clock), else when the task was made.
fn made_at(state: &AppState, task: &AgentTaskRow) -> Option<i64> {
    let since = state
        .store
        .agent_task_started_at(&task.id)
        .ok()
        .flatten()
        .unwrap_or_else(|| task.created_at.clone());
    chrono::DateTime::parse_from_rfc3339(&since)
        .ok()
        .map(|t| t.timestamp())
}

/// Where a run of this task left its files, if anywhere on this node.
fn run_folder(agent: &AgentRow, task: &AgentTaskRow) -> Result<PathBuf, &'static str> {
    if task.preset.as_deref() == Some(hearthloom_core::store::PRESET_FETCH) {
        return Err("a fetch task's folder is removed when its run ends");
    }
    let procedure = task.preset.as_deref() == Some(hearthloom_core::store::PRESET_PROCEDURE);
    if !procedure && !super::harness_of(agent).is_some_and(|h| h.local_folder) {
        return Err("this harness keeps no working folder on this node");
    }
    super::workdir(&agent.config).ok_or("the agent has no working folder set")
}

/// Answer a finished run's checks on the blocking pool (a file check reads
/// the disk, in a child process given up to `FILE_CHECK_WAIT` each): the
/// runner awaits it, so what follows — an order's own after-run — still
/// comes after.
pub async fn after_run_blocking(state: &AppState, agent: &AgentRow, task: &AgentTaskRow, ok: bool) {
    let (state, agent, task) = (state.clone(), agent.clone(), task.clone());
    let _ = tokio::task::spawn_blocking(move || after_run(&state, &agent, &task, ok)).await;
}

/// Answer a finished run's checks (its host calls this as the run ends, off
/// the runtime — `after_run_blocking`).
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
            Check::File { path, any_age } => {
                // `any-age`: a file already there counts too
                let since = if *any_age { None } else { made_at(state, task) };
                let (passed, note) = match &folder {
                    Err(why) => (None, (*why).to_string()),
                    Ok(dir) => match file_present(dir, path, since) {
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
            Check::Script { path, commit } => {
                let (passed, note) = match &folder {
                    Err(why) => (None, (*why).to_string()),
                    Ok(dir) => script_passes(state, dir, &task.id, path, commit),
                };
                if passed == Some(false) {
                    failed.push(note.clone());
                }
                let _ = state
                    .store
                    .answer_task_check(&actor, &task.id, index, passed, &note);
            }
        }
    }
    if !asks.is_empty() {
        // a task in the vault is named on the Agents page only, while the
        // vault is open: a notification shows with it shut
        let body = if task.sensitive {
            "A task from your vault waits for your answer (open the vault to see it).".to_string()
        } else {
            asks.join(" · ")
        };
        let _ = state.store.notify(
            &actor,
            ACTOR,
            "info",
            &format!("Check {}'s work", agent.name),
            &body,
            Some(("#/agents", Some("answer"))),
            Some(&format!("check-ask:{}", task.id)),
        );
        crate::bus::touch(state, "notification.created");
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
    let shown = if task.sensitive {
        "A task from your vault failed a check (open the vault to see it)."
    } else {
        why
    };
    let _ = state.store.notify(
        &actor,
        ACTOR,
        "warn",
        &format!("{}'s run failed a check", agent.name),
        shown,
        Some(("#/agents", Some("see it"))),
        Some(&format!("check-failed:{}", task.id)),
    );
    if let Some(order) = task
        .order_id
        .as_deref()
        .and_then(|id| state.store.order(id).ok().flatten())
    {
        super::orders::escalate(state, &order, "check", shown);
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
    // a run that didn't end well is never checked: what's left unanswered
    // is "not checked", not something to wait for
    let ended_badly = state
        .store
        .agent_task(task_id)
        .ok()
        .flatten()
        .is_some_and(|t| ["failed", "cancelled", "refused"].contains(&t.status.as_str()));
    let verdict = match held.verdict() {
        Some("waiting") if ended_badly => Some("not checked"),
        v => v,
    };
    serde_json::json!({
        "recipe": held.recipe,
        "checks": items,
        "verdict": verdict,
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
        assert_eq!(file_present(&dir, "reports/deps.md", None), Some(Ok(())));
        assert!(matches!(file_present(&dir, "empty.md", None), Some(Err(_))));
        assert!(matches!(
            file_present(&dir, "missing.md", None),
            Some(Err(_))
        ));
        assert!(matches!(file_present(&dir, "reports", None), Some(Err(_))));
        assert!(matches!(
            file_present(&dir, "../outside.md", None),
            Some(Err(_))
        ));
        #[cfg(unix)]
        assert!(matches!(file_present(&dir, "link.md", None), Some(Err(_))));
        assert!(matches!(
            file_present(&tmp.path().join("gone"), "x.md", None),
            Some(Err(_))
        ));
        // a file an earlier run left doesn't answer this run's check
        let now = chrono::Utc::now().timestamp();
        assert_eq!(
            file_present(&dir, "reports/deps.md", Some(now)),
            Some(Ok(()))
        );
        assert!(matches!(
            file_present(&dir, "reports/deps.md", Some(now + 3600)),
            Some(Err(why)) if why.contains("before this task was made")
        ));
    }
}
