//! A HARNESS SPOKEN TO OVER ITS STDIN AND STDOUT: what the ACP bridge
//! (acp.rs) and the Codex runner (codex_app.rs) share — how its process is
//! started, read, written to and ended, and how the files of an edit are
//! shown on a card. What is said on the wire is each one's own.
//!
//! - the process starts with a clean environment (`run_env`), in a session
//!   of its own, its working folder looked at first in child processes
//!   (`folder_state`);
//! - ONE reader, never cancelled, hands over whole lines (`read_lines`);
//! - a wait for a line also watches for a stop and the deadline (`Watch`);
//! - THE END SEQUENCE (`Running::end`) runs at every end: a goodbye, its
//!   input closed, a few seconds' grace, then everything it started is
//!   killed (`child_env::Descendants`), its group, and it. A run that is
//!   dropped instead of ended is swept the same way, at once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::AppState;

/// What starts one run: the program (an absolute path), its arguments and
/// what its environment gets on top of `child_env::inherited()`.
pub struct Start {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// A line from a harness is at most this long (a reply chunk, a tool call).
const LINE_BYTES: usize = 4 * 1024 * 1024;
/// How often a run's descendants are noted while it goes on.
const NOTE_EVERY: Duration = Duration::from_secs(1);
/// How long the goodbye may take to write at the end of a run.
const GOODBYE_WAIT: Duration = Duration::from_secs(2);
/// How long a harness is given to end by itself once its input is closed,
/// before everything it started is killed.
const GRACE: Duration = Duration::from_secs(3);
/// How long one write to the harness may take: one that doesn't read its
/// input can't hold the bridge.
const WRITE_WAIT: Duration = Duration::from_secs(10);

/// The environment a run's process gets: what a child may inherit
/// (`inherited`, `child_env::inherited()`) plus what its harness adds —
/// never a name it is forbidden, whichever of the two holds it.
pub fn run_env(
    inherited: Vec<(String, String)>,
    added: &[(String, String)],
    forbidden: &[&str],
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = inherited
        .into_iter()
        .filter(|(k, _)| !added.iter().any(|(a, _)| a == k))
        .collect();
    env.extend(added.iter().cloned());
    env.retain(|(k, _)| !forbidden.contains(&k.as_str()));
    env
}

/// Is there anything at `path` — a file, a folder, a link (never followed,
/// even one to nowhere)? Asked in a child process given `LOOK_WAIT` (the
/// path can be on a mount that stopped answering — `mount_alive`): None
/// when it can't be told. Blocking.
pub fn present(path: &Path) -> Option<bool> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", "test -e \"$1\" || test -L \"$1\"", "sh"])
        .arg(path)
        .env_clear()
        .envs(crate::child_env::inherited());
    match crate::child_env::run_within(command, None, crate::child_env::LOOK_WAIT) {
        Ok(out) => match out.status.code() {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        },
        Err(_) => None,
    }
}

/// Why the working folder refuses the run, if it does: not there or not
/// answering (`mount_alive`, a child process), or holding an entry the
/// harness must not find there (`present`, a child process, never following
/// a link). Blocking. (Err: whether the folder itself is there, and why.)
pub fn folder_state(
    dir: &Path,
    refused: &[&str],
    label: &str,
) -> std::result::Result<(), (bool, String)> {
    if !(crate::virtual_source::mount_alive(dir) && dir.is_dir()) {
        return Err((
            false,
            format!(
                "the working folder {} isn't there or doesn't answer",
                dir.display()
            ),
        ));
    }
    for name in refused {
        match present(&dir.join(name)) {
            Some(false) => {}
            Some(true) => {
                return Err((
                    true,
                    format!(
                        "the working folder {} holds {name}, which {label} would load as its own \
                         trusted settings — remove it, or choose another folder",
                        dir.display()
                    ),
                ))
            }
            None => {
                return Err((
                    true,
                    format!(
                        "couldn't tell whether the working folder {} holds {name}, so {label} \
                         isn't started there",
                        dir.display()
                    ),
                ))
            }
        }
    }
    Ok(())
}

/// How long a run of this agent may take.
pub fn time_limit(agent: &hearthloom_core::store::AgentRow) -> Duration {
    Duration::from_secs(
        agent.config["timeout_secs"]
            .as_u64()
            .unwrap_or(1800)
            .clamp(60, 86_400),
    )
}

/// The writing side: one JSON message a line.
pub struct Wire {
    stdin: tokio::process::ChildStdin,
    next_id: u64,
}

impl Wire {
    pub async fn send(&mut self, message: &Value) -> Result<()> {
        let mut line = message.to_string();
        line.push('\n');
        tokio::time::timeout(WRITE_WAIT, async {
            self.stdin.write_all(line.as_bytes()).await?;
            self.stdin.flush().await
        })
        .await
        .map_err(|_| anyhow!("it stopped reading what Hearthloom sends"))??;
        Ok(())
    }

    /// The next request's id.
    pub fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// What ends a run from outside the conversation: a stop, or its time.
pub struct Watch<'a> {
    pub state: &'a AppState,
    pub task_id: &'a str,
    pub deadline: tokio::time::Instant,
    pub limit: Duration,
}

impl<'a> Watch<'a> {
    pub fn new(state: &'a AppState, task_id: &'a str, limit: Duration) -> Watch<'a> {
        Watch {
            state,
            task_id,
            deadline: tokio::time::Instant::now() + limit,
            limit,
        }
    }

    /// The time limit alone: a program started to see that it works, for no
    /// task.
    pub fn of_no_task(state: &'a AppState, limit: Duration) -> Watch<'a> {
        Watch::new(state, "", limit)
    }

    /// Err when the run must end now.
    pub fn check(&self) -> Result<()> {
        if !self.task_id.is_empty()
            && !matches!(self.state.store.agent_task(self.task_id), Ok(Some(t)) if t.status == "running")
        {
            bail!("stopped");
        }
        if tokio::time::Instant::now() >= self.deadline {
            bail!(
                "it ran past its time limit ({}s) and was stopped",
                self.limit.as_secs()
            );
        }
        Ok(())
    }

    /// The next line from the harness, watching for a stop and the deadline
    /// meanwhile (the lines come from a reader that is never cancelled, so
    /// none is ever cut).
    pub async fn next_line(
        &self,
        lines: &mut tokio::sync::mpsc::Receiver<String>,
    ) -> Result<String> {
        let mut tick = tokio::time::interval(Duration::from_millis(1500));
        loop {
            tokio::select! {
                line = lines.recv() => {
                    return line.ok_or_else(|| anyhow!("it ended before finishing the task"));
                }
                _ = tick.tick() => self.check()?,
            }
        }
    }
}

type Tree = Arc<Mutex<crate::child_env::Descendants>>;

/// One look at what the process started, off the runtime (`ps`).
async fn note(tree: &Tree) {
    let tree = tree.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(mut t) = tree.lock() {
            t.note();
        }
    })
    .await;
}

/// A harness's process while it runs. `end` is how a run ends it; one
/// DROPPED without that (the request that started a test went away, the
/// task holding the run was cancelled or panicked) ends it too, without the
/// goodbye and the grace (`Process`).
pub struct Running {
    process: Process,
    pub wire: Wire,
    pub lines: tokio::sync::mpsc::Receiver<String>,
}

/// The process, all it started, and who keeps note of that.
struct Process {
    child: tokio::process::Child,
    tree: Tree,
    watching: tokio::task::JoinHandle<()>,
    ended: bool,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.watching.abort();
        if self.ended {
            return;
        }
        // one last look (`ps`) and the kill, on a thread of its own — and
        // waited for: what it started is found through it, so it isn't
        // killed, nor reaped, before. `ps` is given a few seconds at most
        let pid = self.child.id();
        let tree = self.tree.clone();
        let sweep = move || {
            tree.lock().unwrap_or_else(|p| p.into_inner()).kill_all();
        };
        let swept = std::thread::Builder::new()
            .name("harness-drop".into())
            .spawn(sweep);
        if let Ok(swept) = swept {
            let _ = swept.join();
        }
        crate::child_env::kill_group(pid);
        // the process itself: `kill_on_drop`, right after this
    }
}

impl Running {
    /// Start it in `folder` with exactly `env`, in a session of its own.
    pub async fn start(
        start: &Start,
        folder: &Path,
        env: Vec<(String, String)>,
        label: &str,
    ) -> Result<Running> {
        let mut command = tokio::process::Command::new(&start.program);
        command
            .args(&start.args)
            .current_dir(folder)
            .env_clear()
            .envs(env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        crate::child_env::own_session(&mut command);
        let mut child = command
            .spawn()
            .with_context(|| format!("couldn't start {label}"))?;
        // what it starts is noted all the while it runs (a command left
        // running in a session of its own is orphaned the moment its parent
        // ends — looked for only at the end, it would be missed)
        let tree: Tree = Arc::new(Mutex::new(crate::child_env::Descendants::new(child.id())));
        let watching = {
            let tree = tree.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(NOTE_EVERY).await;
                    note(&tree).await;
                }
            })
        };
        let pipes = (child.stdin.take(), child.stdout.take());
        let process = Process {
            child,
            tree,
            watching,
            ended: false,
        };
        let (Some(stdin), Some(stdout)) = pipes else {
            end(process, None, None).await;
            bail!("couldn't talk to {label}");
        };
        Ok(Running {
            process,
            wire: Wire { stdin, next_id: 1 },
            lines: read_lines(stdout),
        })
    }

    /// End it and everything it started (`end`), saying `goodbye` first.
    pub async fn end(self, goodbye: Option<Value>) {
        end(self.process, Some(self.wire), goodbye).await;
    }
}

/// ONE reader, never cancelled: whole lines (each at most LINE_BYTES) into
/// a bounded queue — it stops reading while the queue is full.
fn read_lines(stdout: tokio::process::ChildStdout) -> tokio::sync::mpsc::Receiver<String> {
    let (tx, lines) = tokio::sync::mpsc::channel::<String>(64);
    tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut buf = Vec::new();
            match (&mut reader)
                .take(LINE_BYTES as u64)
                .read_until(b'\n', &mut buf)
                .await
            {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx
                        .send(String::from_utf8_lossy(&buf).into_owned())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
    lines
}

/// THE END SEQUENCE, at every end of a run (its turn ended, a stop, the
/// time limit, a failure): what it started is noted while it is alive; it
/// is told to stop (`goodbye`) and its input closed (a harness then ends on
/// its own); a few seconds' grace, noting again meanwhile — a harness that
/// starts commands in sessions of their own (Codex) leaves them orphaned
/// when it ends, and only what was noted before finds them; then every
/// descendant noted, and its own group, is killed
/// (`Descendants::kill_all`), then its group (`kill_group`) — all BEFORE it
/// is waited on (`kill_group`'s rule).
async fn end(mut process: Process, wire: Option<Wire>, goodbye: Option<Value>) {
    process.watching.abort();
    let tree = process.tree.clone();
    let pid = process.child.id();
    note(&tree).await;
    if let Some(mut wire) = wire {
        if let Some(goodbye) = goodbye {
            let _ = tokio::time::timeout(GOODBYE_WAIT, wire.send(&goodbye)).await;
        }
        // its input closed
        drop(wire);
    }
    let until = tokio::time::Instant::now() + GRACE;
    while tokio::time::Instant::now() < until {
        // ended (or not a child to ask about): no more waiting
        if !matches!(crate::child_env::ended_unreaped(pid), Ok(false)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        note(&tree).await;
    }
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(mut t) = tree.lock() {
            t.kill_all();
        }
    })
    .await;
    crate::child_env::kill_group(pid);
    process.ended = true;
    let _ = process.child.kill().await;
    let _ = process.child.wait().await;
}

/* ————— what a run leaves in the record ————— */

/// Keep a refusal Hearthloom made before any policy, as `decide_tool` keeps
/// its own.
pub fn keep_refusal(state: &AppState, task_id: &str, tool: &str, input: &Value, why: &str) {
    let summary = format!(
        "{tool}: {}",
        hearthloom_core::unseen::reveal(&input.to_string().chars().take(300).collect::<String>())
    );
    let _ = state.store.bump_agent_task_actions(task_id);
    let _ = state.store.add_approval(
        task_id,
        "tool",
        Some(super::classify_tool(tool)),
        &summary,
        &json!({"tool": tool, "input": input, "reason": why}),
        "denied",
        Some("system:governance"),
    );
}

/// The tokens a run used, into the ledger (`subscription:<model>`, at no
/// cost: the owner's plan with `provider` pays), however it ended.
pub fn keep_usage(
    state: &AppState,
    task_id: &str,
    provider: &str,
    model: &str,
    usage: &hearthloom_core::provider::Usage,
    took: Duration,
    ok: bool,
) {
    let model = format!(
        "{}{model}",
        hearthloom_core::provider::SUBSCRIPTION_MODEL_PREFIX
    );
    let _ = state.store.record_llm_usage(
        crate::monitor::node_kind(),
        "agent",
        Some(task_id),
        provider,
        &model,
        "agent",
        usage,
        took.as_millis() as u64,
        if ok { "ok" } else { "error" },
    );
}

/* ————— the card of a call that changes files ————— */

/// Where a call that changes files names them (`files_card`): a list, null
/// for one Hearthloom couldn't read. The card shows it under this name.
pub const FILES: &str = "Files changed";

/// Each once, in the order given.
pub fn unique(files: &mut Vec<Value>) {
    let mut seen = std::collections::HashSet::new();
    files.retain(|f| seen.insert(f.to_string()));
}

/// The input a change of files is decided — and shown — as: `FILES` (every
/// path it names), then each change and each of the call's own arguments in
/// a field of its own, so the card shows them with their lines. A change is
/// an object: its `path`, its text (`oldText`/`newText`, or a `diff`) and
/// whatever else it says.
pub fn files_card(files: Vec<Value>, changes: &[Value], args: Option<&Value>) -> Value {
    let mut input = serde_json::Map::new();
    input.insert(FILES.into(), json!(files));
    let width = changes.len().to_string().len();
    let mut texts: Vec<&str> = Vec::new();
    for (n, change) in changes.iter().enumerate() {
        let n = format!("change {:0width$}", n + 1);
        for (key, value) in change.as_object().into_iter().flatten() {
            let label = match key.as_str() {
                "type" => continue,
                "path" => "file",
                "oldText" => "before",
                "newText" => "after",
                other => other,
            };
            texts.extend(value.as_str().filter(|t| key != "path" && t.len() > 200));
            input.insert(format!("{n}, {label}"), value.clone());
        }
    }
    // its own arguments, a long text already shown in a change not repeated
    let mut args = args.cloned().unwrap_or_else(|| json!({}));
    shorten(&mut args, &texts, 0);
    match args {
        Value::Object(fields) => {
            for (key, value) in fields {
                input.insert(format!("its {key}"), value);
            }
        }
        other => {
            input.insert("its input".into(), other);
        }
    }
    Value::Object(input)
}

/// Every text in `value` that is one of `shown`, replaced by a note.
fn shorten(value: &mut Value, shown: &[&str], depth: usize) {
    match value {
        Value::String(s) if shown.contains(&s.as_str()) => {
            *s = "(the same text as in a change shown here)".into()
        }
        Value::Array(items) if depth < 8 => {
            items.iter_mut().for_each(|i| shorten(i, shown, depth + 1))
        }
        Value::Object(fields) if depth < 8 => fields
            .values_mut()
            .for_each(|i| shorten(i, shown, depth + 1)),
        _ => {}
    }
}
