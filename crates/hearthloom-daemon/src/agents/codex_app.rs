//! THE CODEX RUNNER (governance depth: full): one task on OpenAI's `codex
//! app-server`, spoken to directly over its stdin and stdout — one JSON
//! message a line, like JSON-RPC but without its version field. No adapter
//! and no Node between. What it starts from is codex.rs; the sandbox its
//! commands run in, codex_profile.rs; the process's life, stdio.rs.
//!
//! WHAT IS SAID WHEN THE THREAD OPENS (`thread_params`), for this run only:
//! - the run's permission profile, by name;
//! - its folder UNTRUSTED: Codex then asks about everything (its `untrusted`
//!   policy, which can't be named in a config any more) and loads nothing
//!   the folder holds. Unstated, Codex would mark the folder trusted for
//!   good;
//! - off: terminals a model can type into (only the first command would be
//!   asked about), its own look at images, web search, sub-agents, hooks and
//!   whole-turn permission grants (the last three in the vetted config too);
//! - run secrets and the temp folder, for its commands alone; a command gets
//!   nothing else of Hearthloom's;
//! - Hearthloom's own servers: the record (`/mcp`, when the agent may read
//!   it) and the tool bridge (`/mcp/tools`, when it is granted tools), each
//!   required and each call asked about, but the bridge's, which are decided
//!   where they arrive. Their tokens go in this one message, over stdin:
//!   never in an argument, the environment or a file.
//!
//! BEFORE THE PROMPT the thread must report what was asked for: the approval
//! policy, who reviews, the profile, and that no instructions were loaded
//! (`held`). Anything else ends the run — and so does a later change.
//!
//! EVERY ACTION IS DECIDED BY HEARTHLOOM (`asked`): a command as `Bash`, a
//! change of files as `envelope::FILE_CHANGE`, a tool as
//! `mcp__<server>__<tool>`, each through `tool_permission`. Yes means once —
//! never for the session, never an amendment to a rule. A refusal is
//! `decline`, and the turn goes on. A request of any other kind, or one that
//! asks for more than the action itself, is refused. And an action that RAN
//! without Hearthloom's yes (`ran`), or one of a kind that is off, ends the
//! run.
//!
//! A change of files that is approved isn't held by the sandbox: it is
//! judged by the paths Codex named when it began the item, again right
//! after the yes, and never when that item wasn't seen.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::{AgentRow, AgentTaskRow};
use serde_json::{json, Value};

use super::codex::{line, Install, Line, Pins};
use super::codex_profile::{Plan, NAME};
use super::envelope::{Envelope, FILE_CHANGE};
use super::stdio::{files_card, run_env, time_limit, unique, Running, Watch, Wire};
use crate::AppState;

const LABEL: &str = "Codex";
/// Entries in the working folder that refuse the run. Codex loads nothing
/// from a folder it is told is untrusted; this holds if that ever fails.
const REFUSED_ENTRIES: &[&str] = &[".codex"];
/// How long an answer to one of Hearthloom's own requests may take. Opening
/// a thread starts its tool servers.
const ANSWER_WAIT: Duration = Duration::from_secs(90);
/// The most of the reply kept as the task's result.
const RESULT_CHARS: usize = 20_000;
/// The most items whose changes are kept until they are asked about, and
/// the most changes of one.
const ITEMS_KEPT: usize = 64;
const CHANGES_KEPT: usize = 200;
/// The most messages kept until Codex has answered which turn is ours.
const EARLY_KEPT: usize = 500;
/// The record and the tool bridge, as their tools are named
/// (`mcp__<server>__<tool>`).
const RECORD: &str = "hearthloom";
const BRIDGE: &str = "hearthloom_tools";

/// A server handed to the run. `decides`: its calls are decided where they
/// arrive, so Codex doesn't ask about them.
struct Server {
    name: &'static str,
    url: String,
    token: String,
    decides: bool,
}

/// The servers this run is handed (claude_code.rs `write_mcp_config`'s
/// rules). Codex needs no governance server: it asks over stdin.
fn servers(state: &AppState, agent: &AgentRow, task: &AgentTaskRow, token: &str) -> Vec<Server> {
    let port = std::env::var("HEARTHLOOM_PORT").unwrap_or_else(|_| "43278".into());
    let base = format!("http://127.0.0.1:{port}");
    let mut out = Vec::new();
    if let Some(key) =
        super::secret(&agent.id, "KEY").filter(|_| super::may_read_memory(state, &agent.id))
    {
        out.push(Server {
            name: RECORD,
            url: format!("{base}/mcp"),
            token: key,
            decides: false,
        });
    }
    if !super::tools::bridge_for(agent, task).tools.is_empty() {
        out.push(Server {
            name: BRIDGE,
            url: format!("{base}/mcp/tools"),
            token: token.to_string(),
            decides: true,
        });
    }
    out
}

/// The model the agent is set to, and how hard it thinks: `name`, or
/// `name[effort]` (how the adapter named both).
fn model_of(agent: &AgentRow) -> (Option<String>, Option<String>) {
    let named = agent.config["model"].as_str().map(str::trim).unwrap_or("");
    let (model, effort) = match named.strip_suffix(']').and_then(|n| n.split_once('[')) {
        Some((model, effort)) => (model.trim(), Some(effort.trim().to_string())),
        None => (named, None),
    };
    (
        (!model.is_empty()).then(|| model.to_string()),
        effort.filter(|e| !e.is_empty()),
    )
}

/// What `thread/start` is asked for (see the top of this file).
fn thread_params(
    plan: &Plan,
    folder: &Path,
    temp: &Path,
    secrets: &[(String, String)],
    servers: &[Server],
    agent: &AgentRow,
) -> Value {
    let mut set: serde_json::Map<String, Value> = secrets
        .iter()
        .map(|(name, value)| (name.clone(), json!(value)))
        .collect();
    // after the secrets: none can name it (`check_secret_name`) either way
    set.insert("TMPDIR".into(), json!(temp.display().to_string()));
    let untrusted = json!({"trust_level": "untrusted"});
    let mut projects = serde_json::Map::new();
    for path in [folder, &plan.folder] {
        projects.insert(path.display().to_string(), untrusted.clone());
    }
    let mut config = json!({
        "permissions": {NAME: plan.profile},
        // named here as well as beside `cwd`: signed in, Codex reads the
        // thread's config again before every model call, by itself, and
        // refuses one that holds profiles and chooses none
        "default_permissions": NAME,
        "projects": projects,
        "project_doc_max_bytes": 0,
        "web_search": "disabled",
        "agents.enabled": false,
        "features.unified_exec_tty": false,
        "features.view_image": false,
        "features.hooks": false,
        "features.request_permissions_tool": false,
        "features.exec_permission_approvals": false,
        "features.network_proxy": true,
        "shell_environment_policy.inherit": "core",
        "shell_environment_policy.set": set,
    });
    if !servers.is_empty() {
        let servers: serde_json::Map<String, Value> = servers
            .iter()
            .map(|s| {
                let server = json!({
                    "url": s.url,
                    "http_headers": {"Authorization": format!("Bearer {}", s.token)},
                    "required": true,
                    "default_tools_approval_mode": if s.decides { "approve" } else { "prompt" },
                    // the owner's answer can take minutes, as for Claude Code
                    "tool_timeout_sec": super::tools::MCP_TOOL_TIMEOUT_MS / 1000,
                });
                (s.name.to_string(), server)
            })
            .collect();
        config["mcp_servers"] = json!(servers);
    }
    let (model, effort) = model_of(agent);
    if let Some(effort) = effort {
        config["model_reasoning_effort"] = json!(effort);
    }
    let mut params = json!({
        "cwd": plan.folder.display().to_string(),
        // no transcript is kept
        "ephemeral": true,
        "permissions": NAME,
        "config": config,
    });
    if let Some(model) = model {
        params["model"] = json!(model);
    }
    params
}

/// Err unless a thread runs as it must: asking about everything, with
/// Hearthloom (its "user") deciding, in the run's own profile, with no
/// instructions of anyone else's. `settings`: what the thread reports.
/// `sources`: whether it says where its instructions come from.
fn held(settings: &Value, sources: bool) -> Result<()> {
    let wrong = |what: &str, got: &Value| {
        let got: String = got.to_string().chars().take(120).collect();
        anyhow!("Codex reported {what} {got}, so Hearthloom ended the run")
    };
    if settings["approvalPolicy"] != "untrusted" {
        return Err(wrong("the approval policy", &settings["approvalPolicy"]));
    }
    if settings["approvalsReviewer"] != "user" {
        return Err(wrong(
            "someone else answering for you:",
            &settings["approvalsReviewer"],
        ));
    }
    if settings["activePermissionProfile"]["id"] != NAME {
        return Err(wrong(
            "the permission profile",
            &settings["activePermissionProfile"],
        ));
    }
    if sources
        && !settings["instructionSources"]
            .as_array()
            .is_some_and(Vec::is_empty)
    {
        return Err(wrong(
            "instructions it loaded by itself:",
            &settings["instructionSources"],
        ));
    }
    Ok(())
}

/// One word of a POSIX shell command, read back (`'…'`, `"…"` without an
/// expansion, and plain characters). None when it is anything else.
fn one_word(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    c => out.push(c),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => match chars.next()? {
                        c @ ('$' | '`' | '"' | '\\') => out.push(c),
                        _ => return None,
                    },
                    '$' | '`' => return None,
                    c => out.push(c),
                }
            },
            c if c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c) => out.push(c),
            _ => return None,
        }
    }
    (!text.is_empty()).then_some(out)
}

/// The command inside the shell Codex runs it with (`/bin/zsh -c '…'`), or
/// the whole of it when it isn't exactly that.
fn inner_command(command: &str) -> String {
    let inner = command.split_once(" -c ").and_then(|(shell, rest)| {
        let known = ["/bin/zsh", "/bin/bash", "/bin/sh"].contains(&shell);
        known.then(|| one_word(rest)).flatten()
    });
    inner.unwrap_or_else(|| command.to_string())
}

/// What a command Codex asks about is decided as (`Bash`), or why it is
/// refused outright: it asks for more than to run one command.
fn command_asked(params: &Value, folder: &Path) -> std::result::Result<Value, String> {
    // an older server names no kind: only "command" was one then
    if !matches!(params["kind"].as_str(), Some("command")) && !params["kind"].is_null() {
        return Err(
            "Codex asked to type into a command that is still running, which Hearthloom \
                    never allows"
                .into(),
        );
    }
    for (key, what) in [
        ("networkApprovalContext", "another host"),
        ("additionalPermissions", "wider permissions for a command"),
    ] {
        if !params[key].is_null() {
            return Err(format!(
                "Codex asked for {what}; a run keeps to its envelope"
            ));
        }
    }
    let Some(command) = params["command"].as_str().filter(|c| !c.trim().is_empty()) else {
        return Err("Codex asked to run a command without saying which".into());
    };
    let inner = inner_command(command);
    // run somewhere else, it is another command: shown, and so never one of
    // the read commands the owner wrote
    let shown = match params["cwd"].as_str() {
        Some(cwd) if Path::new(cwd) == folder => inner,
        Some(cwd) => format!("cd '{}' && {inner}", cwd.replace('\'', r"'\''")),
        None => return Err("Codex asked to run a command without saying where".into()),
    };
    let mut input = json!({"command": shown});
    if let Some(reason) = params["reason"].as_str().filter(|r| !r.trim().is_empty()) {
        input["its reason"] = json!(reason);
    }
    Ok(input)
}

/// What a change of files is decided as: every path it names, where a
/// renamed file goes included, and each change with its lines. A change
/// that can't be read whole names a file that can't be told (null), and so
/// is refused (`envelope::judge_edit`).
fn change_asked(changes: &[Value], reason: Option<&str>) -> Value {
    let mut files = Vec::new();
    let mut shown = Vec::new();
    for change in changes {
        let path = &change["path"];
        files.push(if path.is_string() {
            path.clone()
        } else {
            Value::Null
        });
        let kind = &change["kind"];
        let mut entry = json!({"path": path, "diff": change["diff"]});
        match kind["type"].as_str() {
            Some("add") => entry["what"] = json!("a new file"),
            Some("delete") => entry["what"] = json!("deleted"),
            Some("update") => {}
            _ => files.push(Value::Null),
        }
        match &kind["move_path"] {
            Value::Null => {}
            to => {
                entry["moved to"] = to.clone();
                files.push(if to.is_string() {
                    to.clone()
                } else {
                    Value::Null
                });
            }
        }
        if !change["diff"].is_string() {
            files.push(Value::Null);
        }
        shown.push(entry);
    }
    if changes.len() > CHANGES_KEPT {
        files.push(Value::Null);
    }
    unique(&mut files);
    let args = reason
        .filter(|r| !r.trim().is_empty())
        .map(|r| json!({"reason": r}));
    files_card(files, &shown, args.as_ref())
}

/// What ended a turn, as Codex reports it.
#[derive(Default)]
struct Fault {
    info: Value,
    message: String,
}

impl Fault {
    fn of(error: &Value) -> Fault {
        Fault {
            info: error["codexErrorInfo"].clone(),
            message: error["message"].as_str().unwrap_or("").to_string(),
        }
    }

    fn is(&self, kinds: &[&str]) -> bool {
        self.info.as_str().is_some_and(|i| kinds.contains(&i))
            || kinds.iter().any(|k| self.info.get(k).is_some())
    }
}

/// The latest time a window that is used up starts again.
fn resets_at(limits: &Value) -> Option<i64> {
    ["primary", "secondary"]
        .iter()
        .map(|w| &limits[*w])
        .filter(|w| w["usedPercent"].as_f64().is_some_and(|p| p >= 100.0))
        .filter_map(|w| w["resetsAt"].as_i64())
        .max()
}

/// A usage limit in plain words.
fn limit_words(limits: &Value) -> String {
    let again = match resets_at(limits) {
        Some(at) => format!("It can work again from {}.", super::claude_pool::when(at)),
        None => "Codex's own usage page says when it can work again.".to_string(),
    };
    format!("your ChatGPT plan's Codex limit is used up. {again}")
}

/// The sign-in no longer works, in plain words, with what to do.
fn sign_in_words(install: &Install) -> String {
    format!(
        "Codex isn't signed in, or its sign-in has expired. Run this in your own terminal: {}",
        super::codex::sign_in_line(&install.dir, &install.home)
    )
}

/// Is this the answer of a Codex without a working sign-in?
fn needs_sign_in(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("authentication required")
        || m.contains("401")
        || m.contains("unauthorized")
        || m.contains("log out and sign in")
        || m.contains("token_expired")
        || m.contains("refresh token")
}

/// Is the plan's limit reached already, with no credits to go on with?
fn out_of_plan(answer: &Value) -> bool {
    let limits = &answer["rateLimits"];
    let credits = &limits["credits"];
    let more = credits["hasCredits"] == true || credits["unlimited"] == true;
    !more && (answer["ordinaryUsageAllowed"] == false || limits["rateLimitReachedType"].is_string())
}

/// Codex answered one of Hearthloom's requests with an error of its own.
#[derive(Debug)]
struct Declined(String);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Declined {}

/// What a request was answered with.
enum Answer {
    Yes,
    No,
}

/// One run's conversation.
struct Talk<'a> {
    agent: &'a AgentRow,
    task: &'a AgentTaskRow,
    watch: Watch<'a>,
    install: &'a Install,
    /// The folder Codex runs in, links resolved.
    folder: PathBuf,
    /// The servers it was handed, and whether each decides for itself.
    servers: Vec<(&'static str, bool)>,
    thread: Option<String>,
    turn: Option<String>,
    /// While the task is being sent: what Codex says of a turn before it
    /// has answered which turn is ours, kept until it has.
    early: Option<Vec<Value>>,
    /// What each change of files does, from when Codex began it until it is
    /// done.
    changes: VecDeque<(String, Vec<Value>)>,
    /// Items it asked about, answered either way: each is asked about once.
    asked: HashSet<String>,
    /// Items Hearthloom said yes to that haven't ended, each with what the
    /// yes was for (a command and where it runs).
    allowed: HashMap<String, Value>,
    /// Tool calls it said yes to that haven't ended, by server and tool.
    calls: HashMap<(String, String), usize>,
    /// It was allowed something that may change something.
    did_something: bool,
    model: String,
    /// Tokens of the whole thread, as last reported.
    tokens: Value,
    limits: Value,
    fault: Option<Fault>,
    last: String,
    answer: Option<String>,
}

/// Send one of Hearthloom's requests; its id.
async fn request(wire: &mut Wire, method: &str, params: Value) -> Result<u64> {
    let id = wire.id();
    let mut message = json!({"id": id, "method": method});
    if !params.is_null() {
        message["params"] = params;
    }
    wire.send(&message).await?;
    Ok(id)
}

type Lines = tokio::sync::mpsc::Receiver<String>;

impl Talk<'_> {
    /// Ask Codex something and wait for its answer, hearing what it says
    /// meanwhile.
    async fn ask(
        &mut self,
        wire: &mut Wire,
        lines: &mut Lines,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let id = request(wire, method, params).await?;
        let until = tokio::time::Instant::now() + ANSWER_WAIT;
        loop {
            let line = tokio::time::timeout_at(until, self.watch.next_line(lines))
                .await
                .map_err(|_| anyhow!("Codex gave no answer within {}s", ANSWER_WAIT.as_secs()))??;
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_some() {
                self.hear(wire, &message).await?;
            } else if message["id"] == json!(id) {
                if let Some(error) = message.get("error") {
                    let why = error["message"]
                        .as_str()
                        .unwrap_or("it refused")
                        .to_string();
                    return Err(anyhow::Error::new(Declined(why)));
                }
                return Ok(message["result"].clone());
            }
        }
    }

    /// One message that isn't an answer. Ok(true): the turn is over.
    async fn hear(&mut self, wire: &mut Wire, message: &Value) -> Result<bool> {
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        let of_turn = params["turnId"]
            .as_str()
            .or_else(|| params["turn"]["id"].as_str());
        if let Some(early) = self.early.as_mut().filter(|_| of_turn.is_some()) {
            if early.len() >= EARLY_KEPT {
                bail!(
                    "Codex began working without saying on which task, so Hearthloom ended the run"
                );
            }
            early.push(message.clone());
            return Ok(false);
        }
        if let Some(id) = message.get("id") {
            let answer = self.asked(method, params).await?;
            wire.send(&reply(id, method, answer)).await?;
            // a stop seen while the owner was asked ends the run now
            self.watch.check()?;
            return Ok(false);
        }
        // another thread is a sub-agent's, and those are off
        if let (Some(own), Some(other)) = (&self.thread, params["threadId"].as_str()) {
            if own != other {
                bail!("Codex started an agent of its own, which Hearthloom doesn't allow, so the run was ended");
            }
        }
        // a turn Hearthloom didn't start: nothing it says counts as the
        // task's, and nothing it does was allowed (`ran`)
        let other = of_turn.is_some() && of_turn != self.turn.as_deref();
        let kind = params["item"]["type"].as_str().unwrap_or("");
        match method {
            "item/started" if other => off(kind)?,
            "item/completed" if other && kind == "agentMessage" => {}
            "item/fileChange/patchUpdated" | "error" | "turn/completed" if other => {}
            "thread/settings/updated" => held(&params["threadSettings"], false)?,
            "thread/tokenUsage/updated" => self.tokens = params["tokenUsage"]["total"].clone(),
            "account/rateLimits/updated" => self.note_limits(&params["rateLimits"]),
            "item/started" => self.began(&params["item"])?,
            "item/fileChange/patchUpdated" => self.changed(params)?,
            "item/completed" => {
                if other {
                    // a yes of the task's turn is not that one's to use
                    self.allowed
                        .remove(params["item"]["id"].as_str().unwrap_or(""));
                }
                self.ran(&params["item"])?
            }
            "item/commandExecution/terminalInteraction" => {
                // polling a command sends nothing; typing is never asked about
                if params["stdin"].as_str().is_some_and(|s| !s.is_empty()) {
                    bail!("Codex typed into a running command without asking, so Hearthloom ended the run");
                }
            }
            "hook/started" | "item/autoApprovalReview/started" => {
                bail!("Codex used something that is turned off for its runs ({method}), so Hearthloom ended the run");
            }
            // one it goes on from is tried again by Codex itself
            "error" if params["willRetry"] != true => {
                self.fault = Some(Fault::of(&params["error"]));
            }
            "turn/completed" if of_turn.is_some() => {
                let turn = &params["turn"];
                self.turn = None;
                return match turn["status"].as_str() {
                    Some("completed") => Ok(true),
                    Some("interrupted") => Err(anyhow!("it stopped before finishing")),
                    _ => {
                        if !turn["error"].is_null() {
                            self.fault = Some(Fault::of(&turn["error"]));
                        }
                        Err(self.failure())
                    }
                };
            }
            _ => {}
        }
        Ok(false)
    }

    /// Notices are partial: one without a window says nothing about it.
    fn note_limits(&mut self, limits: &Value) {
        for window in ["primary", "secondary"] {
            if !limits[window].is_null() {
                self.limits[window] = limits[window].clone();
            }
        }
    }

    /// Codex began an item. One it asked about never begins again: a yes
    /// is for what it was given for, once.
    fn began(&mut self, item: &Value) -> Result<()> {
        let id = item["id"].as_str().unwrap_or("");
        let kind = item["type"].as_str().unwrap_or("");
        if matches!(kind, "fileChange" | "commandExecution") && self.asked.contains(id) {
            bail!("Codex began an action again after it was decided, so Hearthloom ended the run");
        }
        match kind {
            "fileChange" => {
                let changes = item["changes"].as_array().cloned().unwrap_or_default();
                self.changes.retain(|(known, _)| known != id);
                if self.changes.len() >= ITEMS_KEPT {
                    self.changes.pop_front();
                }
                self.changes.push_back((id.to_string(), changes));
                Ok(())
            }
            kind => off(kind),
        }
    }

    /// What a change of files does was restated: after the yes, only the
    /// same again.
    fn changed(&mut self, params: &Value) -> Result<()> {
        let id = params["itemId"].as_str().unwrap_or("");
        let changes = params["changes"].as_array().cloned().unwrap_or_default();
        let Some((_, known)) = self.changes.iter_mut().find(|(known, _)| known == id) else {
            return Ok(());
        };
        if *known != changes && self.allowed.contains_key(id) {
            bail!("Codex changed an edit after it was approved, so Hearthloom ended the run");
        }
        *known = changes;
        Ok(())
    }

    /// Codex ended an item. ONE THAT RAN WITHOUT A YES ENDS THE RUN: under
    /// the policy this thread reported that can't happen, so if it does,
    /// nothing else Codex says of itself can be relied on.
    fn ran(&mut self, item: &Value) -> Result<()> {
        let id = item["id"].as_str().unwrap_or("");
        let status = item["status"].as_str().unwrap_or("");
        let unasked = |what: &str| {
            Err(anyhow!(
                "Codex {what} without asking Hearthloom, so the run was ended"
            ))
        };
        match item["type"].as_str().unwrap_or("") {
            "commandExecution" => {
                let ran = !item["exitCode"].is_null() || status == "completed";
                let yes = self.allowed.remove(id);
                if ran && yes.is_none() {
                    return unasked("ran a command");
                }
                if ran && yes != Some(command_of(item)) {
                    return unasked("ran another command than the one allowed,");
                }
            }
            "fileChange" => {
                self.changes.retain(|(known, _)| known != id);
                let yes = self.allowed.remove(id);
                if status == "completed" && yes != Some(an_edit()) {
                    return unasked("changed files");
                }
            }
            "mcpToolCall" => {
                let server = item["server"].as_str().unwrap_or("");
                if self.servers.contains(&(BRIDGE, true)) && server == BRIDGE {
                    // decided, and refused or not, where it arrived
                    self.did_something = true;
                    return Ok(());
                }
                let call = (
                    server.to_string(),
                    item["tool"].as_str().unwrap_or("").to_string(),
                );
                match self.calls.get_mut(&call).filter(|n| **n > 0) {
                    Some(left) => *left -= 1,
                    None if status == "completed" => return unasked("used a tool"),
                    None => {}
                }
            }
            "agentMessage" => {
                let text = item["text"].as_str().unwrap_or("").to_string();
                if item["phase"] == "final_answer" {
                    self.answer = Some(text.clone());
                }
                if !text.trim().is_empty() {
                    self.last = text;
                }
            }
            kind => off(kind)?,
        }
        Ok(())
    }

    /// Decide one request of Codex's. Only these three kinds are ever
    /// allowed, each for this once.
    async fn asked(&mut self, method: &str, params: &Value) -> Result<Answer> {
        let ours = self.thread.is_some()
            && self.turn.is_some()
            && params["threadId"].as_str() == self.thread.as_deref()
            && params["turnId"].as_str() == self.turn.as_deref();
        // the action it asks about: one of its own tools' has a name, and is
        // asked about once (a tool server's is counted instead)
        let item = match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                Some(params["itemId"].as_str().unwrap_or("").to_string())
            }
            _ => None,
        };
        let decided = match method {
            _ if !ours => Err((
                format!("Codex: {method}"),
                "Codex asked for something outside the task's own turn".to_string(),
            )),
            _ if item.as_ref().is_some_and(|i| i.trim().is_empty()) => Err((
                format!("Codex: {method}"),
                "Codex asked about an action without saying which".to_string(),
            )),
            _ if item.as_ref().is_some_and(|i| !self.asked.insert(i.clone())) => Err((
                format!("Codex: {method}"),
                "Codex asked again about an action that was decided already".to_string(),
            )),
            "item/commandExecution/requestApproval" => command_asked(params, &self.folder)
                .map(|input| ("Bash".to_string(), input))
                .map_err(|why| ("Bash".to_string(), why)),
            "item/fileChange/requestApproval" => self
                .edit_asked(params)
                .map(|input| (FILE_CHANGE.to_string(), input))
                .map_err(|why| (FILE_CHANGE.to_string(), why)),
            "mcpServer/elicitation/request" => self.call_asked(params),
            _ => Err((
                format!("Codex: {method}"),
                "Codex asked for a kind of permission Hearthloom never gives".to_string(),
            )),
        };
        let (tool, input) = match decided {
            Ok(asked) => asked,
            Err((tool, why)) => {
                self.refuse(&tool, params, &why);
                return Ok(Answer::No);
            }
        };
        if !self.decide(&tool, &input).await? {
            return Ok(Answer::No);
        }
        // what the yes covers, so that what runs is held to it
        match item {
            None => {
                let call = (
                    params["serverName"].as_str().unwrap_or("").to_string(),
                    params["_meta"]["tool_name"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                );
                *self.calls.entry(call).or_default() += 1;
                self.did_something |= super::classify_call(&tool, &input) != "read";
            }
            Some(item) => {
                let yes = match tool.as_str() {
                    "Bash" => command_of(params),
                    _ => an_edit(),
                };
                self.allowed.insert(item, yes);
                self.did_something = true;
            }
        }
        Ok(Answer::Yes)
    }

    /// `tool_permission`, within the run's deadline (the owner's answer can
    /// take minutes).
    async fn decide(&self, tool: &str, input: &Value) -> Result<bool> {
        let decided = tokio::time::timeout_at(
            self.watch.deadline,
            super::tool_permission(self.watch.state, &self.task.id, tool, input),
        )
        .await;
        match decided {
            Ok((allowed, _why)) => Ok(allowed),
            Err(_) => {
                self.watch.check()?;
                Ok(false)
            }
        }
    }

    /// Keep a refusal Hearthloom made before any policy, as `decide_tool`
    /// keeps its own.
    fn refuse(&self, tool: &str, input: &Value, why: &str) {
        let summary = format!(
            "{tool}: {}",
            hearthloom_core::unseen::reveal(
                &input.to_string().chars().take(300).collect::<String>()
            )
        );
        let store = &self.watch.state.store;
        let _ = store.bump_agent_task_actions(&self.task.id);
        let _ = store.add_approval(
            &self.task.id,
            "tool",
            Some(super::classify_tool(tool)),
            &summary,
            &json!({"tool": tool, "input": input, "reason": why}),
            "denied",
            Some("system:governance"),
        );
    }

    /// What an edit it asks about does, from when it began it.
    fn edit_asked(&self, params: &Value) -> std::result::Result<Value, String> {
        if !params["grantRoot"].is_null() {
            return Err(
                "Codex asked to write anywhere in a folder from now on; each change is \
                        asked about on its own"
                    .into(),
            );
        }
        let id = params["itemId"].as_str().unwrap_or("");
        let seen = self.changes.iter().find(|(known, _)| known == id);
        match seen {
            Some((_, changes)) if !changes.is_empty() => {
                Ok(change_asked(changes, params["reason"].as_str()))
            }
            _ => Err("Codex asked to change files without saying which".into()),
        }
    }

    /// The tool call an elicitation asks about. Anything else a server
    /// could ask the owner this way is refused.
    fn call_asked(&self, params: &Value) -> std::result::Result<(String, Value), (String, String)> {
        let server = params["serverName"].as_str().unwrap_or("");
        let meta = &params["_meta"];
        let named = meta["tool_name"].as_str().filter(|t| {
            !t.is_empty()
                && t.len() <= 128
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        });
        let known = self.servers.iter().any(|(name, _)| *name == server);
        let call = params["mode"] == "form" && meta["codex_approval_kind"] == "mcp_tool_call";
        match named {
            Some(tool) if known && call => {
                let input = match &meta["tool_params"] {
                    Value::Null => json!({}),
                    given => given.clone(),
                };
                Ok((format!("mcp__{server}__{tool}"), input))
            }
            _ => Err((
                "Codex: a tool server's question".to_string(),
                "a tool server asked for something other than one of its tools".to_string(),
            )),
        }
    }

    /// Why the turn failed, in plain words.
    fn failure(&self) -> anyhow::Error {
        let none = Fault::default();
        let fault = self.fault.as_ref().unwrap_or(&none);
        let said: String = fault.message.chars().take(600).collect();
        let why = if fault.is(&["usageLimitExceeded"]) {
            // Codex's own words carry the time when its notices don't
            match resets_at(&self.limits) {
                None if said.contains("try again") => {
                    format!("your ChatGPT plan's Codex limit is used up. Codex says: {said}")
                }
                _ => limit_words(&self.limits),
            }
        } else if fault.is(&[
            "apiKeySpendLimitExceeded",
            "projectSpendLimitExceeded",
            "organizationSpendLimitExceeded",
        ]) {
            format!("a spending limit set with OpenAI was reached: {said}")
        } else if fault.is(&["unauthorized"]) {
            sign_in_words(self.install)
        } else if fault.is(&["contextWindowExceeded"]) {
            "the task grew too long for the model".to_string()
        } else if fault.is(&["rateLimitExceeded", "serverOverloaded"]) {
            format!("OpenAI's service is too busy right now: {said}")
        } else if fault.is(&["modelNotFound"]) {
            format!("Codex can't use the model this agent is set to: {said}")
        } else if said.is_empty() {
            "it stopped without saying why".to_string()
        } else {
            said
        };
        anyhow!("{why}")
    }

    /// The tokens this run used, into the ledger (`subscription:<model>`, at
    /// no cost: the owner's ChatGPT plan pays), however it ended.
    fn record_usage(&self, took: Duration, ok: bool) {
        let n = |key: &str| self.tokens[key].as_i64().unwrap_or(0).max(0);
        let (cached, written) = (n("cachedInputTokens"), n("cacheWriteInputTokens"));
        let usage = hearthloom_core::provider::Usage {
            // Codex counts what came from the cache as input too
            input_tokens: (n("inputTokens") - cached - written).max(0),
            output_tokens: n("outputTokens"),
            cache_creation_tokens: written,
            cache_read_tokens: cached,
        };
        if self.tokens.is_null() {
            return;
        }
        let model = format!(
            "{}{}",
            hearthloom_core::provider::SUBSCRIPTION_MODEL_PREFIX,
            self.model
        );
        let _ = self.watch.state.store.record_llm_usage(
            crate::monitor::node_kind(),
            "agent",
            Some(&self.task.id),
            "codex",
            &model,
            "agent",
            &usage,
            took.as_millis() as u64,
            if ok { "ok" } else { "error" },
        );
    }

    /// The whole run: hello, the sign-in and the plan's limit, the thread,
    /// its checks, the turn.
    async fn converse(
        &mut self,
        wire: &mut Wire,
        lines: &mut Lines,
        thread: Value,
    ) -> Result<String> {
        self.ask(wire, lines, "initialize", hello()).await?;
        wire.send(&json!({"method": "initialized"})).await?;
        match self
            .ask(wire, lines, "account/rateLimits/read", Value::Null)
            .await
        {
            Ok(answer) => {
                self.note_limits(&answer["rateLimits"]);
                if out_of_plan(&answer) {
                    bail!("{}", limit_words(&self.limits));
                }
            }
            Err(e) => match e.downcast_ref::<Declined>() {
                Some(Declined(why)) if needs_sign_in(why) => {
                    bail!("{}", sign_in_words(self.install))
                }
                // the usage page may be out of reach while the model isn't
                Some(_) => {}
                None => return Err(e),
            },
        }
        let opened = self.ask(wire, lines, "thread/start", thread).await?;
        // BEFORE ANYTHING IS SENT: what it runs as
        held(&opened, true)?;
        if opened["cwd"].as_str().map(Path::new) != Some(self.folder.as_path()) {
            bail!("Codex opened another folder than the one it was given, so Hearthloom ended the run");
        }
        self.model = opened["model"].as_str().unwrap_or("unknown").to_string();
        let id = opened["thread"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Codex opened no thread"))?;
        self.thread = Some(id.to_string());
        let prompt = format!(
            "{}{}",
            super::preamble(self.agent),
            super::brief_for_model(self.task)
        );
        let params = json!({"threadId": id, "input": [{"type": "text", "text": prompt}]});
        // it may begin before it answers which turn this is
        self.early = Some(Vec::new());
        let started = self.ask(wire, lines, "turn/start", params).await?;
        let turn = started["turn"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Codex didn't begin the task"))?;
        self.turn = Some(turn.to_string());
        let mut over = false;
        for message in self.early.take().unwrap_or_default() {
            over = over || self.hear(wire, &message).await?;
        }
        while !over {
            let line = self.watch.next_line(lines).await?;
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            over = message.get("method").is_some() && self.hear(wire, &message).await?;
        }
        let said = self.answer.as_deref().unwrap_or(&self.last).trim();
        Ok(if said.is_empty() {
            "(it finished without a reply)".to_string()
        } else {
            said.chars().take(RESULT_CHARS).collect()
        })
    }
}

/// The command an approval or an item names, and where it runs: what a yes
/// was given for, and what ran.
fn command_of(named: &Value) -> Value {
    json!([named["command"], named["cwd"]])
}

/// What a yes for a change of files is kept as: never what one for a command
/// is, so neither is used for the other.
fn an_edit() -> Value {
    json!("edit")
}

/// Err for an item of a kind that is turned off for every run; Ok for one
/// that does nothing by itself (its words, its plan) or is asked about.
fn off(kind: &str) -> Result<()> {
    let what = match kind {
        "userMessage" | "agentMessage" | "reasoning" | "plan" | "contextCompaction" | "sleep"
        | "commandExecution" | "fileChange" | "mcpToolCall" | "functionCallOutput" => return Ok(()),
        "webSearch" => "searched the web",
        "imageView" => "opened an image",
        "collabAgentToolCall" | "subAgentActivity" => "started an agent of its own",
        other => {
            bail!("Codex did something Hearthloom doesn't know ({other}), so the run was ended")
        }
    };
    bail!("Codex {what}, which is turned off for its runs, so Hearthloom ended the run")
}

fn hello() -> Value {
    json!({
        "clientInfo": {"name": "hearthloom", "title": "Hearthloom",
                       "version": env!("CARGO_PKG_VERSION")},
        // permission profiles are behind it
        "capabilities": {"experimentalApi": true},
    })
}

/// The answer to a request, in the words its kind takes.
fn reply(id: &Value, method: &str, answer: Answer) -> Value {
    let yes = matches!(answer, Answer::Yes);
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"decision": if yes { "accept" } else { "decline" }})
        }
        "mcpServer/elicitation/request" => {
            json!({"action": if yes { "accept" } else { "decline" },
                   "content": null, "_meta": null})
        }
        _ => {
            return json!({"id": id, "error": {"code": -32601,
                "message": "Hearthloom doesn't allow this"}})
        }
    };
    json!({"id": id, "result": result})
}

/// A run's own temp folder, gone with it.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Result<Temp> {
        // beside the system's other temp files, never in Hearthloom's data
        let dir = std::env::temp_dir().join(format!(
            "hearthloom-codex-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            make.mode(0o700);
        }
        make.create(&dir)?;
        let real = std::fs::canonicalize(&dir);
        Ok(Temp(real.unwrap_or(dir)))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Removes its tool servers' scratch folders when the run ends.
struct ToolScratch(PathBuf);

impl Drop for ToolScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Why a kind of task doesn't run on Codex, if it doesn't.
fn not_here(task: &AgentTaskRow) -> Option<&'static str> {
    super::envelope::is_fetch(task).then_some(
        "a Codex agent can't run a fetch task yet: only Claude Code agents fetch under the fetch \
         envelope",
    )
}

/// Run one task and return its report. NEVER RUN A SECOND TIME: every
/// failure, a usage limit too, ends the task (only a run on the Claude
/// account pool goes back to the queue), since what it did by then would be
/// done again.
pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    token: &str,
    pins: &'static Pins,
) -> Result<String> {
    if let Some(why) = not_here(task) {
        bail!("{why}");
    }
    let workdir = super::workdir(&agent.config)
        .ok_or_else(|| anyhow!("choose a working folder for {}", agent.name))?;
    let folder = workdir.clone();
    tokio::task::spawn_blocking(move || {
        super::stdio::folder_state(&folder, REFUSED_ENTRIES, LABEL)
    })
    .await?
    .map_err(|(_, why)| anyhow!("{why}"))?;
    let install = super::codex::ready(agent, pins).await?;
    // as it is now: no path dropped, one that has come to lead into
    // Hearthloom's data since it was set refuses the run (`plan`)
    let envelope = Envelope::of(agent).for_task(task);
    let temp = Temp::new()?;
    let plan = planned(state, &envelope, &workdir, &install, &temp).await?;
    let servers = servers(state, agent, task, token);
    let _scratch = ToolScratch(
        state
            .home
            .root()
            .join("agents")
            .join("tool-scratch")
            .join(&task.id),
    );
    let secrets = super::envelope::run_env(&envelope);
    let thread = thread_params(&plan, &workdir, &temp.0, &secrets, &servers, agent);
    // what this process gets is what its calls are judged by while it runs
    let _launch = super::envelope::launch(
        &task.id,
        super::envelope::Launched {
            enforcement: super::envelope::profile_enforcement(&envelope),
            envelope,
            cwd: workdir,
        },
    );
    let start = install.start();
    let env = run_env(
        crate::child_env::inherited(),
        &start.env,
        super::codex::FORBIDDEN_ENV,
    );
    let began = std::time::Instant::now();
    let mut running = Running::start(&start, &plan.folder, env, LABEL).await?;
    let mut talk = Talk {
        agent,
        task,
        watch: Watch::new(state, &task.id, time_limit(agent)),
        install: &install,
        folder: plan.folder.clone(),
        servers: servers.iter().map(|s| (s.name, s.decides)).collect(),
        thread: None,
        turn: None,
        early: None,
        changes: VecDeque::new(),
        asked: HashSet::new(),
        allowed: HashMap::new(),
        calls: HashMap::new(),
        did_something: false,
        model: String::new(),
        tokens: Value::Null,
        limits: json!({}),
        fault: None,
        last: String::new(),
        answer: None,
    };
    let result = talk
        .converse(&mut running.wire, &mut running.lines, thread)
        .await;
    // whatever happened, it and everything it started end now
    let goodbye = talk.turn.as_ref().map(|turn| {
        json!({"id": running.wire.id(), "method": "turn/interrupt",
               "params": {"threadId": talk.thread, "turnId": turn}})
    });
    running.end(goodbye).await;
    talk.record_usage(began.elapsed(), result.is_ok());
    result.map_err(|e| {
        if talk.did_something {
            anyhow!(
                "{e:#} (it had already done part of the task, so it isn't started again by itself)"
            )
        } else {
            e
        }
    })
}

/// The sandbox a run gets (`codex_profile::plan`), off the runtime: a run's,
/// and the one the agent's test makes to see that a run can have it.
async fn planned(
    state: &AppState,
    envelope: &Envelope,
    folder: &Path,
    install: &Install,
    temp: &Temp,
) -> Result<Plan> {
    let (envelope, folder, install) = (envelope.clone(), folder.to_path_buf(), install.clone());
    let (data, temp) = (state.home.root().to_path_buf(), temp.0.clone());
    tokio::task::spawn_blocking(move || {
        super::codex_profile::plan(&envelope, &folder, &data, &install, &temp)
    })
    .await?
}

/// The Agents page's test of a Codex agent: each finding as a plain line —
/// the folder, the vetted files, Codex's home, whether ITS ENVELOPE can be
/// held in that folder (the very plan a run makes) and what its commands
/// can't do there, and whether its sign-in WORKS, asked of Codex itself
/// (`account/rateLimits/read`: no model call).
pub async fn check(state: &AppState, agent: &AgentRow, pins: &'static Pins) -> Value {
    let workdir = super::workdir(&agent.config);
    let (workdir_ok, folder) = match workdir.clone() {
        None => (false, line(false, "choose a working folder")),
        Some(dir) => {
            let shown = format!("working folder: {}", dir.display());
            let looked = tokio::task::spawn_blocking(move || {
                super::stdio::folder_state(&dir, REFUSED_ENTRIES, LABEL)
            })
            .await
            .unwrap_or_else(|_| Err((false, "the working folder couldn't be looked at".into())));
            match looked {
                Ok(()) => (true, line(true, shown)),
                Err((there, why)) => (there, line(false, why)),
            }
        }
    };
    let mut lines = vec![folder];
    let (found, install) = super::codex::survey(agent, pins).await;
    lines.extend(found);
    if let Some(install) = &install {
        if let Some(workdir) = workdir.filter(|_| workdir_ok) {
            let plan = match Temp::new() {
                Ok(temp) => planned(state, &Envelope::of(agent), &workdir, install, &temp).await,
                Err(e) => Err(e),
            };
            match plan {
                Ok(plan) => {
                    lines.push(line(true, "its sandbox can hold its envelope here"));
                    lines.extend(plan.notes.into_iter().map(|note| line(true, note)));
                }
                Err(e) => lines.push(line(false, format!("no run would start: {e:#}"))),
            }
        }
        lines.push(signed_in(install).await);
    }
    let error = lines.iter().find(|l| !l.ok).map(|l| l.text.clone());
    let version = install.map(|_| format!("codex {}", pins.codex_version));
    let lines: Vec<String> = lines.into_iter().map(|l| l.text).collect();
    json!({"ok": error.is_none(), "version": version, "workdir_ok": workdir_ok,
           "error": error, "lines": lines})
}

/// Start Codex, ask it for the plan's limits, end it.
async fn signed_in(install: &Install) -> Line {
    let start = install.start();
    let env = run_env(
        crate::child_env::inherited(),
        &start.env,
        super::codex::FORBIDDEN_ENV,
    );
    // in its own home: no folder of the owner's is touched
    let mut running = match Running::start(&start, &install.home, env, LABEL).await {
        Ok(running) => running,
        Err(e) => return line(false, format!("{e:#}")),
    };
    let answer = tokio::time::timeout(ANSWER_WAIT, limits_of(&mut running)).await;
    running.end(None).await;
    match answer {
        Ok(Ok(answer)) => {
            let limits = &answer["rateLimits"];
            if out_of_plan(&answer) {
                return line(
                    false,
                    format!("signed in to Codex, but {}", limit_words(limits)),
                );
            }
            let used = limits["primary"]["usedPercent"].as_f64();
            line(
                true,
                match used {
                    Some(used) => format!("signed in to Codex ({used:.0}% of its limit used)"),
                    None => "signed in to Codex".to_string(),
                },
            )
        }
        Ok(Err(e)) => match e.downcast_ref::<Declined>() {
            Some(Declined(why)) if needs_sign_in(why) => line(false, sign_in_words(install)),
            Some(Declined(why)) => line(
                false,
                format!("Codex couldn't say whether its sign-in works: {why}"),
            ),
            None => line(false, format!("Codex didn't answer: {e:#}")),
        },
        Err(_) => line(false, "Codex didn't answer"),
    }
}

async fn limits_of(running: &mut Running) -> Result<Value> {
    for (method, params) in [
        ("initialize", hello()),
        ("account/rateLimits/read", Value::Null),
    ] {
        let id = request(&mut running.wire, method, params).await?;
        let answer = loop {
            let text = running
                .lines
                .recv()
                .await
                .ok_or_else(|| anyhow!("it ended"))?;
            let Ok(message) = serde_json::from_str::<Value>(text.trim()) else {
                continue;
            };
            // it has nothing to ask here: whatever it asks is refused
            if let (Some(method), Some(their)) = (message["method"].as_str(), message.get("id")) {
                running.wire.send(&reply(their, method, Answer::No)).await?;
            } else if message["id"] == json!(id) {
                break message;
            }
        };
        if let Some(error) = answer.get("error") {
            let why = error["message"]
                .as_str()
                .unwrap_or("it refused")
                .to_string();
            return Err(anyhow::Error::new(Declined(why)));
        }
        if method == "initialize" {
            running.wire.send(&json!({"method": "initialized"})).await?;
        } else {
            return Ok(answer["result"].clone());
        }
    }
    bail!("it gave no answer")
}
