//! THE ACP BRIDGE (0.5.102): a harness that speaks the Agent Client
//! Protocol (JSON-RPC over stdio — `initialize`, `session/new`,
//! `session/prompt`, the agent asking `session/request_permission`), run
//! with Hearthloom as the client. First profile: Antigravity's `agy acp`
//! (Google's Gemini agent).
//!
//! What it holds, and what it doesn't — depth PARTIAL (the catalog):
//! - every permission the agent asks for is decided by `tool_permission`
//!   (the stop switch, limits, policy, taint rule, the owner's approval),
//!   under the kind the agent gives the call (`acp:<kind>:<tool>`,
//!   `classify_tool`); a refusal is answered with the agent's own "reject"
//!   option, never "always";
//! - what the agent does WITHOUT asking — reading files, its own hooks and
//!   settings, whatever its own sandbox lets through — Hearthloom can't
//!   see, so its task is tainted from the start (`taint_if_unseen`) and every
//!   action it does ask about waits for the owner by default, and dispatch
//!   judges everything it can do (`dispatch_classes`);
//! - the client offers no file or terminal methods of its own, and the
//!   session gets no MCP servers: nothing of the record or the tool bridge
//!   reaches it yet;
//! - the process starts with a clean environment (`child_env::inherited()`
//!   — never a run's secrets), in the agent's working folder, a session of
//!   its own, with the harness's own sandbox flag; it is killed with
//!   everything it started at every end (a stop, the time limit, the end of
//!   the turn).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use hearthloom_core::store::{AgentRow, AgentTaskRow};

use crate::AppState;

/// How one ACP harness is started.
pub struct Profile {
    /// Its program, found on the PATH (or the agent's `path_key` setting).
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// The config key that names the program by its absolute path.
    pub path_key: &'static str,
    /// What the Agents page calls it.
    pub label: &'static str,
}

/// Antigravity's ACP server: no telemetry, its terminal sandbox on, never
/// its "skip permissions" flag.
pub const ANTIGRAVITY: Profile = Profile {
    program: "agy",
    args: &["acp", "--disable-telemetry", "--sandbox"],
    path_key: "agy_path",
    label: "Antigravity",
};

/// A line from the agent is at most this long (a reply chunk, a tool call).
const LINE_BYTES: usize = 4 * 1024 * 1024;
/// The most of the agent's reply kept as the task's result.
const RESULT_CHARS: usize = 20_000;
const HELLO_WAIT: Duration = Duration::from_secs(60);

/// The program to run: the agent's setting (an absolute path), else the
/// PATH and the usual places a launchd daemon's short PATH leaves out.
pub fn find_program(agent: &AgentRow, profile: &Profile) -> Result<PathBuf> {
    // a hosted node runs only what it was set up with: an agent's own path
    // to a program is ignored there, as Claude Code's is (`find_claude`)
    let named = if crate::registry_client::unreviewed_install_allowed() {
        agent.config[profile.path_key].as_str()
    } else {
        None
    };
    if let Some(p) = named.map(str::trim).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        if !p.is_absolute() || !p.is_file() {
            bail!("{} isn't a program here", p.display());
        }
        return Ok(p);
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/bin"));
    }
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    dirs.into_iter()
        .map(|d| d.join(profile.program))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            anyhow!(
                "{} isn't installed where Hearthloom can find it",
                profile.program
            )
        })
}

/// What a permission request is decided as: `acp:<kind>:<tool>` (the kind
/// the agent gives the call — read, edit, delete, move, search, execute,
/// think, fetch, other) and the call's input.
pub fn decided_as(tool_call: &Value) -> (String, Value) {
    let kind = tool_call["kind"]
        .as_str()
        .filter(|k| k.chars().all(|c| c.is_ascii_alphabetic() || c == '_'))
        .unwrap_or("other");
    let name: String = tool_call["name"]
        .as_str()
        .or(tool_call["title"].as_str())
        .unwrap_or("tool")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let input = tool_call
        .get("rawInput")
        .or(tool_call.get("args"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    (format!("acp:{kind}:{name}"), input)
}

/// The option that answers a decision: allow ONCE, or reject once — never
/// an "always" option, which would let later calls skip Hearthloom. None
/// when the agent offers none of that kind (the request is then cancelled).
pub fn option_for(options: &Value, allow: bool) -> Option<String> {
    let want = if allow { "allow_once" } else { "reject_once" };
    let list = options.as_array()?;
    let by_kind = |k: &str| {
        list.iter()
            .find(|o| o["kind"].as_str() == Some(k))
            .and_then(|o| o["optionId"].as_str())
            .map(String::from)
    };
    by_kind(want).or_else(|| {
        if allow {
            None
        } else {
            by_kind("reject_always")
        }
    })
}

struct Wire {
    stdin: tokio::process::ChildStdin,
    next_id: u64,
}

/// How long one write to the agent may take: one that doesn't read its
/// input can't hold the bridge.
const WRITE_WAIT: Duration = Duration::from_secs(10);

impl Wire {
    async fn send(&mut self, message: &Value) -> Result<()> {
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

    async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        Ok(id)
    }
}

/// What ends a run from outside the conversation: a stop, or its time.
struct Watch<'a> {
    state: &'a AppState,
    task_id: &'a str,
    deadline: tokio::time::Instant,
    limit: Duration,
}

impl Watch<'_> {
    /// Err when the run must end now.
    fn check(&self) -> Result<()> {
        if !matches!(self.state.store.agent_task(self.task_id), Ok(Some(t)) if t.status == "running")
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

    /// The next line from the agent, watching for a stop and the deadline
    /// meanwhile (the lines come from a reader that is never cancelled, so
    /// none is ever cut).
    async fn next_line(&self, lines: &mut tokio::sync::mpsc::Receiver<String>) -> Result<String> {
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

/// Run one task on an ACP harness and return the agent's reply.
pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    profile: &Profile,
) -> Result<String> {
    let workdir = super::workdir(&agent.config)
        .ok_or_else(|| anyhow!("choose a working folder for {}", agent.name))?;
    // probed in a child process first: a folder on a mount that stopped
    // answering would hold a thread for good (`mount_alive`)
    let probe = workdir.clone();
    let alive = tokio::task::spawn_blocking(move || {
        crate::virtual_source::mount_alive(&probe) && probe.is_dir()
    })
    .await
    .unwrap_or(false);
    if !alive {
        bail!(
            "the working folder {} isn't there or doesn't answer",
            workdir.display()
        );
    }
    let program = find_program(agent, profile)?;
    let mut command = tokio::process::Command::new(&program);
    command
        .args(profile.args)
        .current_dir(&workdir)
        .env_clear()
        .envs(crate::child_env::inherited())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::child_env::own_session(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("couldn't start {}", profile.label))?;
    let pid = child.id();
    let result = converse(state, agent, task, &mut child, &workdir).await;
    // whatever happened, it and everything it started end now — signalled
    // before it is waited on (child_env::kill_group)
    crate::child_env::kill_group(pid);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

async fn converse(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    child: &mut tokio::process::Child,
    workdir: &std::path::Path,
) -> Result<String> {
    let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    // ONE reader, never cancelled: whole lines (each at most LINE_BYTES)
    // into a bounded queue — it stops reading while the queue is full
    let (tx, mut lines) = tokio::sync::mpsc::channel::<String>(64);
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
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
    let mut wire = Wire { stdin, next_id: 1 };
    let limit = Duration::from_secs(
        agent.config["timeout_secs"]
            .as_u64()
            .unwrap_or(1800)
            .clamp(60, 86_400),
    );
    let watch = Watch {
        state,
        task_id: &task.id,
        deadline: tokio::time::Instant::now() + limit,
        limit,
    };

    // hello, then a session in the working folder (no MCP servers)
    let hello = wire
        .request(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false}}),
        )
        .await?;
    let said = answer_to(&watch, &mut lines, &mut wire, hello, HELLO_WAIT).await?;
    if said["protocolVersion"].as_u64() != Some(1) {
        bail!("it speaks ACP version {}, not 1", said["protocolVersion"]);
    }
    let new = wire
        .request(
            "session/new",
            json!({"cwd": workdir.display().to_string(), "mcpServers": []}),
        )
        .await?;
    let session = answer_to(&watch, &mut lines, &mut wire, new, HELLO_WAIT).await?["sessionId"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow!("it opened no session"))?;
    if let Some(model) = agent.config["model"]
        .as_str()
        .filter(|m| !m.trim().is_empty())
    {
        let set = wire
            .request(
                "session/set_model",
                json!({"sessionId": session, "modelId": model}),
            )
            .await?;
        // a harness that can't choose keeps its own
        if let Err(e) = answer_to(&watch, &mut lines, &mut wire, set, HELLO_WAIT).await {
            if format!("{e}") == "stopped" || format!("{e}").contains("time limit") {
                return Err(e);
            }
        }
    }

    let prompt = format!("{}{}", super::preamble(agent), super::brief_for_model(task));
    let turn = wire
        .request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": prompt}]}),
        )
        .await?;
    let mut reply = String::new();
    let ended = loop {
        let line = match watch.next_line(&mut lines).await {
            Ok(line) => line,
            Err(e) => break Err(e),
        };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
            match message.get("id").cloned() {
                Some(id) => {
                    if let Err(e) =
                        answer_request(&watch, task, &mut wire, method, id, &message["params"])
                            .await
                    {
                        break Err(e);
                    }
                }
                None => {
                    if method == "session/update" {
                        note_update(&message["params"]["update"], &mut reply);
                    }
                }
            }
            continue;
        }
        if message.get("id") == Some(&json!(turn)) {
            if let Some(err) = message.get("error") {
                break Err(anyhow!(
                    "{}",
                    err["message"].as_str().unwrap_or("it refused the task")
                ));
            }
            // only a turn it ended itself is a finished task
            break match message["result"]["stopReason"].as_str().unwrap_or("") {
                "end_turn" => Ok(()),
                "refusal" => Err(anyhow!("it refused the task")),
                "cancelled" => Err(anyhow!("it stopped before finishing")),
                "max_tokens" | "max_turn_requests" => Err(anyhow!(
                    "it ran out of room before finishing ({})",
                    message["result"]["stopReason"].as_str().unwrap_or("")
                )),
                other => Err(anyhow!("it ended its turn without finishing ({other:?})")),
            };
        }
    };
    if let Err(e) = ended {
        // a stop or the time limit: the agent is told, briefly, before the
        // process is ended (`run`)
        let _ = wire
            .send(&json!({"jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": session}}))
            .await;
        return Err(e);
    }
    let reply = reply.trim();
    Ok(if reply.is_empty() {
        "(it finished without a reply)".to_string()
    } else {
        reply.chars().take(RESULT_CHARS).collect()
    })
}

/// Wait for the answer to request `id` (answering what the agent asks
/// meanwhile — nothing is offered before the session, so "not supported"),
/// watching for a stop and the deadline.
async fn answer_to(
    watch: &Watch<'_>,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
    wire: &mut Wire,
    id: u64,
    wait: Duration,
) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let line = tokio::time::timeout_at(deadline, watch.next_line(lines))
            .await
            .map_err(|_| anyhow!("no answer within {}s", wait.as_secs()))??;
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if message.get("method").is_some() {
            if let Some(their) = message.get("id").cloned() {
                wire.send(&json!({"jsonrpc": "2.0", "id": their,
                    "error": {"code": -32601, "message": "not supported"}}))
                    .await?;
            }
            continue;
        }
        if message.get("id") == Some(&json!(id)) {
            if let Some(err) = message.get("error") {
                bail!("{}", err["message"].as_str().unwrap_or("an error"));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

/// What the agent asks of the client during the turn: a permission is
/// decided by Hearthloom — within the run's deadline (the owner's answer can
/// take minutes; a stop is seen by `tool_permission` itself) — and nothing
/// else is offered.
async fn answer_request(
    watch: &Watch<'_>,
    task: &AgentTaskRow,
    wire: &mut Wire,
    method: &str,
    id: Value,
    params: &Value,
) -> Result<()> {
    if method != "session/request_permission" {
        return wire
            .send(&json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "not supported"}}))
            .await;
    }
    let (tool, input) = decided_as(&params["toolCall"]);
    let decided = tokio::time::timeout_at(
        watch.deadline,
        super::tool_permission(watch.state, &task.id, &tool, &input),
    )
    .await;
    let allowed = match decided {
        Ok((allowed, _why)) => allowed,
        Err(_) => {
            watch.check()?;
            false
        }
    };
    let outcome = match option_for(&params["options"], allowed) {
        Some(option) => json!({"outcome": "selected", "optionId": option}),
        None => json!({"outcome": "cancelled"}),
    };
    wire.send(&json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}))
        .await?;
    // a stop seen while the owner was asked ends the run now
    watch.check()
}

/// Keep the agent's reply as it streams (its message chunks only — its
/// thoughts and tool calls aren't the reply).
fn note_update(update: &Value, reply: &mut String) {
    if update["sessionUpdate"].as_str() == Some("agent_message_chunk") {
        if let Some(text) = update["content"]["text"].as_str() {
            if reply.chars().count() < RESULT_CHARS {
                reply.push_str(text);
            }
        }
    }
}

/// Is the harness here, as this agent is set up? (The Agents page's test.)
pub async fn check(agent: &AgentRow, profile: &Profile) -> Value {
    let workdir = super::workdir(&agent.config);
    let workdir_ok = workdir.as_ref().is_some_and(|w| w.is_dir());
    let version = match find_program(agent, profile) {
        Ok(path) => tokio::process::Command::new(path)
            .arg("--version")
            .env_clear()
            .envs(crate::child_env::inherited())
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Err(_) => None,
    };
    let error = match (&workdir, workdir_ok, &version) {
        (None, _, _) => Some("choose a working folder".to_string()),
        (Some(dir), false, _) => Some(format!(
            "the working folder {} doesn't exist",
            dir.display()
        )),
        (_, _, None) => Some(format!(
            "{} isn't installed where Hearthloom can find it",
            profile.label
        )),
        _ => None,
    };
    json!({"ok": error.is_none(), "version": version, "workdir_ok": workdir_ok, "error": error})
}
