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
use std::time::{Duration, Instant};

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
    if let Some(p) = agent.config[profile.path_key]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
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

impl Wire {
    async fn send(&mut self, message: &Value) -> Result<()> {
        let mut line = message.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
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

/// Run one task on an ACP harness and return the agent's reply.
pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    profile: &Profile,
) -> Result<String> {
    let workdir = super::workdir(&agent.config)
        .ok_or_else(|| anyhow!("choose a working folder for {}", agent.name))?;
    if !workdir.is_dir() {
        bail!("the working folder {} doesn't exist", workdir.display());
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
    let mut lines = BufReader::new(stdout);
    let mut wire = Wire { stdin, next_id: 1 };
    let timeout = Duration::from_secs(
        agent.config["timeout_secs"]
            .as_u64()
            .unwrap_or(1800)
            .clamp(60, 86_400),
    );
    let started = Instant::now();

    // hello, then a session in the working folder (no MCP servers)
    let hello = wire
        .request(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false}}),
        )
        .await?;
    let said = answer_to(&mut lines, &mut wire, hello, HELLO_WAIT).await?;
    if said["protocolVersion"].as_u64() != Some(1) {
        bail!("it speaks ACP version {}, not 1", said["protocolVersion"]);
    }
    let new = wire
        .request(
            "session/new",
            json!({"cwd": workdir.display().to_string(), "mcpServers": []}),
        )
        .await?;
    let session = answer_to(&mut lines, &mut wire, new, HELLO_WAIT).await?["sessionId"]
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
        // a harness that can't choose keeps its own: said in the reply
        let _ = answer_to(&mut lines, &mut wire, set, HELLO_WAIT).await;
    }

    let prompt = format!("{}{}", super::preamble(agent), super::brief_for_model(task));
    let turn = wire
        .request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": prompt}]}),
        )
        .await?;
    let mut reply = String::new();
    let mut tick = tokio::time::interval(Duration::from_millis(1500));
    loop {
        tokio::select! {
            line = read_line(&mut lines) => {
                let Some(line) = line? else {
                    bail!("it ended before finishing the task");
                };
                let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
                    match message.get("id").cloned() {
                        Some(id) => answer_request(state, task, &mut wire, method, id, &message["params"]).await?,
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
                        bail!("{}", err["message"].as_str().unwrap_or("it refused the task"));
                    }
                    let stop = message["result"]["stopReason"].as_str().unwrap_or("end_turn");
                    if stop == "refusal" {
                        bail!("it refused the task");
                    }
                    break;
                }
            }
            _ = tick.tick() => {
                if !matches!(state.store.agent_task(&task.id), Ok(Some(t)) if t.status == "running") {
                    let _ = wire.send(&json!({"jsonrpc": "2.0", "method": "session/cancel",
                        "params": {"sessionId": session}})).await;
                    bail!("stopped");
                }
                if started.elapsed() > timeout {
                    bail!("it ran past its time limit ({}s) and was stopped", timeout.as_secs());
                }
            }
        }
    }
    let reply = reply.trim();
    Ok(if reply.is_empty() {
        "(it finished without a reply)".to_string()
    } else {
        reply.chars().take(RESULT_CHARS).collect()
    })
}

/// A line from the agent, at most `LINE_BYTES`; None at its end.
async fn read_line(lines: &mut BufReader<tokio::process::ChildStdout>) -> Result<Option<String>> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let n = (&mut *lines)
        .take(LINE_BYTES as u64)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// Wait for the answer to request `id` (answering what the agent asks
/// meanwhile — nothing is offered before the session, so "not supported").
async fn answer_to(
    lines: &mut BufReader<tokio::process::ChildStdout>,
    wire: &mut Wire,
    id: u64,
    wait: Duration,
) -> Result<Value> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = tokio::time::timeout(left, read_line(lines))
            .await
            .map_err(|_| anyhow!("no answer within {}s", wait.as_secs()))??
            .ok_or_else(|| anyhow!("it ended before answering"))?;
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
/// decided by Hearthloom; nothing else is offered.
async fn answer_request(
    state: &AppState,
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
    let (allowed, _why) = super::tool_permission(state, &task.id, &tool, &input).await;
    let outcome = match option_for(&params["options"], allowed) {
        Some(option) => json!({"outcome": "selected", "optionId": option}),
        None => json!({"outcome": "cancelled"}),
    };
    wire.send(&json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}))
        .await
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
