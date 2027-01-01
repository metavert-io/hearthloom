//! THE ACP BRIDGE (0.5.102): a harness that speaks the Agent Client
//! Protocol (JSON-RPC over stdio — `initialize`, `session/new`,
//! `session/prompt`, the agent asking `session/request_permission`), run
//! with Hearthloom as the client. Profiles: Antigravity's `agy acp`
//! (Google's Gemini agent) and Codex (OpenAI's, codex.rs — only from its
//! vetted, pinned install).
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
//!   plus only what its profile adds — never a run's secrets, never a name
//!   the profile forbids), in the agent's working folder, a session of its
//!   own, with the harness's own sandbox flag; it is killed with
//!   everything it started at every end (a stop, the time limit, the end of
//!   the turn) — THE END SEQUENCE (`end`): `session/cancel`, its input
//!   closed, a few seconds' grace, then every descendant noted while it was
//!   alive is killed with its own group (`child_env::Descendants`: a harness
//!   can start commands in sessions of their own, which `kill_group`
//!   misses), then its group, before it is waited on;
//! - a profile can require a session MODE (`required_mode`: the run ends
//!   before the prompt unless `session/new` reports it, and as soon as the
//!   agent reports another), refuse a working folder holding certain
//!   entries (`refused_entries`, looked for without following a link, in a
//!   child process), decide kinds whose approval runs OUTSIDE the harness's
//!   own sandbox as `other` with a note on the card (`unsandboxed_kinds`),
//!   and refuse some calls before any policy (`refused_tools`) — all in
//!   `judge`, which `envelope::judge` asks first.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use hearthloom_core::store::{AgentRow, AgentTaskRow};

use crate::AppState;

/// How one ACP harness is started and held.
pub struct Profile {
    /// What the Agents page and its errors call it.
    pub label: &'static str,
    pub launch: Launch,
    /// The session mode the agent must report after `session/new` (and
    /// keep): the run ends before the prompt otherwise. None: any.
    pub required_mode: Option<&'static str>,
    /// Entries in the working folder that refuse the run (each looked for
    /// without following a link).
    pub refused_entries: &'static [&'static str],
    /// Kinds whose approval runs the call OUTSIDE the harness's own
    /// sandbox: decided as `other`, with `unsandboxed_note` on the card.
    pub unsandboxed_kinds: &'static [&'static str],
    pub unsandboxed_note: &'static str,
    /// Tool names (the part after the kind, compared without case or
    /// punctuation) refused before any policy, whatever kind they come with.
    pub refused_tools: &'static [&'static str],
    /// It gives a diff for every file it changes, before it asks: an edit
    /// it asks about without one is refused (`decided_as`).
    pub gives_every_diff: bool,
    /// Environment names the harness is never given, whatever adds them.
    pub forbidden_env: &'static [&'static str],
}

/// How its process is started.
pub enum Launch {
    /// A program found on the PATH (or by the agent's `path_key` setting,
    /// an absolute path), with fixed arguments.
    OnPath {
        program: &'static str,
        args: &'static [&'static str],
        path_key: &'static str,
    },
    /// Codex: Node by its absolute path running the adapter's script, from
    /// the vetted install only (codex.rs).
    PinnedCodex(&'static super::codex::Pins),
}

/// What starts one run: the program (an absolute path), its arguments and
/// what its environment gets on top of `child_env::inherited()`.
pub struct Start {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Antigravity's ACP server: no telemetry, its terminal sandbox on, never
/// its "skip permissions" flag.
pub const ANTIGRAVITY: Profile = Profile {
    label: "Antigravity",
    launch: Launch::OnPath {
        program: "agy",
        args: &["acp", "--disable-telemetry", "--sandbox"],
        path_key: "agy_path",
    },
    required_mode: None,
    refused_entries: &[],
    unsandboxed_kinds: &[],
    unsandboxed_note: "",
    refused_tools: &[],
    gives_every_diff: false,
    forbidden_env: &[],
};

/// Codex (OpenAI) through `@agentclientprotocol/codex-acp`, from the vetted
/// install only (codex.rs). Its read-only mode is required: a missing or
/// misspelled one falls back to "Auto review", where a model approves
/// escalations in the owner's place. A `.codex` folder in the working
/// folder would be loaded as trusted settings (the adapter trusts every
/// session's folder) — rules that skip approval, hooks, MCP servers — so it
/// refuses the run. In this mode Codex runs ordinary commands unasked
/// inside its read-only, no-network sandbox and asks only to leave it:
/// approving a command card runs that command unsandboxed, so `execute` is
/// decided as `other`. Its whole-turn permission requests are never granted
/// (the profile's config turns that tool off; refused if it comes anyway).
pub const CODEX: Profile = Profile {
    label: "Codex",
    launch: Launch::PinnedCodex(&super::codex::PINS),
    required_mode: Some(super::codex::MODE),
    refused_entries: &[".codex"],
    unsandboxed_kinds: &["execute"],
    unsandboxed_note: "approving this runs the command outside Codex's sandbox, with network \
                       access and write access everywhere your account can write",
    refused_tools: &["request_permissions"],
    gives_every_diff: true,
    forbidden_env: super::codex::FORBIDDEN_ENV,
};

/// A line from the agent is at most this long (a reply chunk, a tool call).
const LINE_BYTES: usize = 4 * 1024 * 1024;
/// The most of the agent's reply kept as the task's result.
const RESULT_CHARS: usize = 20_000;
const HELLO_WAIT: Duration = Duration::from_secs(60);

/// The program to run: the agent's setting (an absolute path), else the
/// PATH and the usual places a launchd daemon's short PATH leaves out.
pub fn find_program(agent: &AgentRow, program: &str, path_key: &str) -> Result<PathBuf> {
    // a hosted node runs only what it was set up with: an agent's own path
    // to a program is ignored there, as Claude Code's is (`find_claude`)
    let named = if crate::registry_client::unreviewed_install_allowed() {
        agent.config[path_key].as_str()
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
        .map(|d| d.join(program))
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("{program} isn't installed where Hearthloom can find it"))
}

/// What starts this agent's run on `profile`.
pub async fn start_for(agent: &AgentRow, profile: &Profile) -> Result<Start> {
    match &profile.launch {
        Launch::OnPath {
            program,
            args,
            path_key,
        } => Ok(Start {
            program: find_program(agent, program, path_key)?,
            args: args.iter().map(|a| a.to_string()).collect(),
            env: Vec::new(),
        }),
        Launch::PinnedCodex(pins) => super::codex::start(agent, pins).await,
    }
}

/// The environment a run's process gets: what a child may inherit
/// (`inherited`, `child_env::inherited()`) plus what its profile adds —
/// never a name the profile forbids, whichever of the two holds it.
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
/// even one to nowhere)? Asked in a child process given two seconds (the
/// path can be on a mount that stopped answering — `mount_alive`): None
/// when it can't be told. Blocking.
pub fn present(path: &std::path::Path) -> Option<bool> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", "test -e \"$1\" || test -L \"$1\"", "sh"])
        .arg(path)
        .env_clear()
        .envs(crate::child_env::inherited());
    match crate::child_env::run_within(command, None, Duration::from_secs(2)) {
        Ok(out) => match out.status.code() {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        },
        Err(_) => None,
    }
}

/// How a call an ACP harness asks about is judged where its profile says
/// more than its kind (`classify_tool`'s `acp:` arm): refused outright
/// (`refused_tools`), or a kind whose approval runs outside the harness's
/// sandbox — decided as `other`, the card saying so (`unsandboxed_kinds`).
/// A call that changes files is held to the files it names too
/// (`envelope::acp_edit`), under every class that applies. None: by its
/// kind alone. A call whose agent or harness can't be read is
/// `other` (fail closed). `envelope::judge` asks this first.
pub fn judge(
    state: &AppState,
    task: &AgentTaskRow,
    tool: &str,
    input: &Value,
) -> Option<super::envelope::Judgement> {
    let rest = tool.strip_prefix("acp:")?;
    // the harness the run STARTED on (kept with the task), never the
    // agent's setting now: the owner can change that while a run goes on
    let started = state
        .store
        .agent_task_harness(&task.id)
        .ok()
        .flatten()
        .and_then(|h| super::harness(&h));
    let profile = match started {
        Some(h) => h.acp,
        // a run that kept no harness: the agent's, as before
        None => task
            .agent_id
            .as_deref()
            .and_then(|id| state.store.agent(id).ok().flatten())
            .and_then(|a| super::harness_of(&a))
            .and_then(|h| h.acp),
    };
    let Some(profile) = profile else {
        return Some(super::envelope::Judgement {
            classes: vec!["other"],
            why: Some("Hearthloom couldn't read which harness asked".into()),
            refuse: None,
        });
    };
    let (kind, name) = rest.split_once(':').unwrap_or((rest, ""));
    let said = judge_with(profile, kind, name);
    if said.as_ref().is_some_and(|j| j.refuse.is_some()) {
        return said;
    }
    let Some(files) = input.get(FILES) else {
        return said;
    };
    // a call that changes files is held to the files it names as well, and
    // decided under every class that applies, whatever kind it gives
    let whole = kind == "delete" || kind == "move";
    let mut edit = super::envelope::acp_edit(state, run_folder(&task.id).as_deref(), files, whole);
    if edit.refuse.is_some() {
        return Some(edit);
    }
    let (classes, why) = match said {
        Some(said) => (said.classes, said.why),
        None => (vec![super::classify_tool(tool)], None),
    };
    for class in classes {
        if !edit.classes.contains(&class) {
            edit.classes.push(class);
        }
    }
    edit.why = match (edit.why, why) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    Some(edit)
}

/// The folder each ACP run was STARTED in, by its task: what its edits are
/// held to while it runs, whatever the agent's setting says by then.
fn run_folders() -> &'static std::sync::Mutex<std::collections::HashMap<String, PathBuf>> {
    static RUNS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, PathBuf>>> =
        std::sync::OnceLock::new();
    RUNS.get_or_init(Default::default)
}

fn run_folder(task_id: &str) -> Option<PathBuf> {
    let runs = run_folders().lock().unwrap_or_else(|p| p.into_inner());
    runs.get(task_id).cloned()
}

/// Forgets a run's folder when the run ends, however it ends.
pub struct RunFolder(String);

impl Drop for RunFolder {
    fn drop(&mut self) {
        let mut runs = run_folders().lock().unwrap_or_else(|p| p.into_inner());
        runs.remove(&self.0);
    }
}

/// Record the folder a run is started in (`run`, before it starts it).
pub fn started_in(task_id: &str, folder: &std::path::Path) -> RunFolder {
    let mut runs = run_folders().lock().unwrap_or_else(|p| p.into_inner());
    runs.insert(task_id.to_string(), folder.to_path_buf());
    RunFolder(task_id.to_string())
}

/// `judge` for a known profile: the call's kind and tool name as decided
/// (`decided_as`).
pub fn judge_with(profile: &Profile, kind: &str, name: &str) -> Option<super::envelope::Judgement> {
    let squash = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    // the name is the agent's (often a free-text title): any name that
    // carries a refused tool's name counts
    if profile
        .refused_tools
        .iter()
        .any(|t| squash(name).contains(&squash(t)))
    {
        return Some(super::envelope::Judgement {
            classes: vec!["other"],
            why: None,
            refuse: Some(format!(
                "{} asked for wider permissions for the rest of its turn, which Hearthloom never \
                 grants: it would let later actions skip asking",
                profile.label
            )),
        });
    }
    if profile.unsandboxed_kinds.contains(&kind) {
        return Some(super::envelope::Judgement {
            classes: vec!["other"],
            why: Some(profile.unsandboxed_note.to_string()),
            refuse: None,
        });
    }
    None
}

/// Kinds that change files.
const EDIT_KINDS: &[&str] = &["edit", "delete", "move"];

/// Where a call that changes files names them (`decided_as`): a list, null
/// for one Hearthloom couldn't read. The card shows it under this name.
pub const FILES: &str = "Files changed";

/// The most tool calls of a turn kept until they are asked about (`Calls`),
/// and the most parts (diffs, places) of one.
const CALLS_KEPT: usize = 64;
const CALL_PARTS: usize = 400;

/// WHAT THE AGENT SAID OF EACH CALL BEFORE ASKING ABOUT IT. A permission
/// request may carry less than the `tool_call` update before it: Codex's
/// adapter gives an edit's diffs — and where a renamed file goes — only
/// there. A request is decided with both.
#[derive(Default)]
pub struct Calls(std::collections::VecDeque<(String, Value)>);

impl Calls {
    /// Note a `tool_call` or `tool_call_update`; any other update is none.
    pub fn note(&mut self, update: &Value) {
        let start = match update["sessionUpdate"].as_str() {
            Some("tool_call") => true,
            Some("tool_call_update") => false,
            _ => return,
        };
        let Some(id) = update["toolCallId"].as_str() else {
            return;
        };
        let at = self.0.iter().position(|(known, _)| known == id);
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            if let Some(at) = at {
                self.0.remove(at);
            }
            return;
        }
        match at {
            Some(at) => self.0[at].1 = joined(&self.0[at].1, update),
            None if start => {
                if self.0.len() >= CALLS_KEPT {
                    self.0.pop_front();
                }
                self.0
                    .push_back((id.to_string(), joined(&json!({}), update)));
            }
            None => {}
        }
    }

    /// The call a request asks about, with what was said of it before.
    pub fn with(&self, request: &Value) -> Value {
        let known = request["toolCallId"]
            .as_str()
            .and_then(|id| self.0.iter().find(|(known, _)| known == id));
        match known {
            Some((_, known)) => joined(known, request),
            None => request.clone(),
        }
    }
}

/// `later` over `earlier`: its fields where it has them, the places and the
/// diffs of both (each once). One with too many parts to keep names a file
/// that can't be told (null), so it is refused.
fn joined(earlier: &Value, later: &Value) -> Value {
    let mut out = earlier.as_object().cloned().unwrap_or_default();
    for (key, value) in later.as_object().into_iter().flatten() {
        if value.is_null() {
            continue;
        }
        let both = match (out.get(key), value) {
            (Some(Value::Array(had)), Value::Array(has))
                if key == "locations" || key == "content" =>
            {
                let mut all = had.clone();
                for part in has {
                    if !all.contains(part) {
                        all.push(part.clone());
                    }
                }
                Value::Array(all)
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), both);
    }
    let parts = |key: &str| out.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    if parts("content") > CALL_PARTS || parts("locations") > CALL_PARTS {
        out.remove("content");
        out.insert("locations".into(), json!([null]));
    }
    Value::Object(out)
}

/// What a permission request is decided as: `acp:<kind>:<tool>` (the kind
/// the agent gives the call — read, edit, delete, move, search, execute,
/// think, fetch, other) and the call's input. `call` is the request with
/// what was said of it before (`Calls::with`).
///
/// A CALL THAT CHANGES FILES ALWAYS SAYS WHICH: its input is `FILES` (every
/// path it names: its places, its diffs, its own arguments), then each diff
/// and each of its arguments in a field of its own, so the card shows them
/// with their lines. An agent may give the file nowhere but in `locations`
/// (Codex), and a card without it would ask the owner to approve an edit of
/// they can't see what. So is a call that gives no kind but a place.
///
/// `every_diff`: the agent gives a diff for every file it changes, so a
/// place without one is a change that wasn't given whole — a rename's other
/// end would be missing (`Profile::gives_every_diff`).
pub fn decided_as(call: &Value, every_diff: bool) -> (String, Value) {
    let given = call["kind"]
        .as_str()
        .filter(|k| k.chars().all(|c| c.is_ascii_alphabetic() || c == '_'));
    let kind = given.unwrap_or("other");
    let name: String = call["name"]
        .as_str()
        .or(call["title"].as_str())
        .unwrap_or("tool")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let tool = format!("acp:{kind}:{name}");
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let args = call
        .get("rawInput")
        .filter(|a| !a.is_null())
        .or(call.get("args"))
        .filter(|a| !a.is_null());
    // a place is `{path}`, or the path itself (Codex's adapter)
    let places: Vec<Value> = list(&call["locations"])
        .into_iter()
        .map(|l| if l.is_string() { l } else { l["path"].clone() })
        .collect();
    let diffs: Vec<Value> = list(&call["content"])
        .into_iter()
        .filter(|c| c["type"] == "diff")
        .collect();
    let edits = EDIT_KINDS.contains(&kind)
        || !diffs.is_empty()
        || (given.is_none_or(|k| k == "other") && !places.is_empty());
    if !edits {
        let input = match args {
            Some(args) => args.clone(),
            None if !places.is_empty() => json!({ "at": places }),
            None => json!({}),
        };
        return (tool, input);
    }
    let unique = |files: &mut Vec<Value>| {
        let mut seen = std::collections::HashSet::new();
        files.retain(|f| seen.insert(f.to_string()));
    };
    let mut changed: Vec<Value> = diffs.iter().map(|d| d["path"].clone()).collect();
    unique(&mut changed);
    let mut files = places;
    unique(&mut files);
    let missing = every_diff && (changed.is_empty() || changed.len() < files.len());
    files.append(&mut changed);
    if let Some(args) = args {
        paths_in(args, kind == "move", 0, &mut files);
    }
    unique(&mut files);
    // a move names two ends
    if missing || (kind == "move" && files.len() < 2) {
        files.push(Value::Null);
    }
    let mut input = serde_json::Map::new();
    input.insert(FILES.into(), json!(files));
    let width = diffs.len().to_string().len();
    let mut texts: Vec<&str> = Vec::new();
    for (n, diff) in diffs.iter().enumerate() {
        let n = format!("change {:0width$}", n + 1);
        for (key, value) in diff.as_object().into_iter().flatten() {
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
    // its own arguments, a long text already shown in a diff not repeated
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
    (tool, Value::Object(input))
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

/// How deep a call's own arguments are read for paths.
const ARGS_DEPTH: usize = 8;

/// Every path a call's own arguments name, by their names (`path`,
/// `TargetFile`…; for a move `source`, `to` and the like too, which in an
/// edit are often the text to replace) or as the keys of a map. Arguments
/// nested too deep to read name a file that can't be told (null).
fn paths_in(args: &Value, moves: bool, depth: usize, out: &mut Vec<Value>) {
    if depth > ARGS_DEPTH {
        out.push(Value::Null);
        return;
    }
    // an empty optional field names nothing
    let text = |v: &Value| v.as_str().is_some_and(|t| !t.trim().is_empty());
    match args {
        Value::Object(fields) => {
            for (name, value) in fields {
                let key: String = name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                let names = [
                    "path",
                    "paths",
                    "file",
                    "files",
                    "filename",
                    "dir",
                    "directory",
                    "folder",
                    "uri",
                ]
                .iter()
                .any(|n| key.ends_with(n))
                    || (moves
                        && [
                            "source",
                            "src",
                            "destination",
                            "dest",
                            "dst",
                            "target",
                            "from",
                            "to",
                            "oldname",
                            "newname",
                            "old",
                            "new",
                        ]
                        .contains(&key.as_str()));
                match value {
                    Value::String(_) if names && text(value) => out.push(value.clone()),
                    Value::Array(items) if names => {
                        out.extend(items.iter().filter(|i| text(i)).cloned())
                    }
                    _ => {}
                }
                if name.contains('/') {
                    out.push(json!(name));
                }
                if value.is_object() || value.is_array() {
                    paths_in(value, moves, depth + 1, out);
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .filter(|i| i.is_object() || i.is_array())
            .for_each(|i| paths_in(i, moves, depth + 1, out)),
        _ => {}
    }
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

/// How long `session/cancel` may take to write at the end of a run.
/// How often a run's descendants are noted while it goes on.
const NOTE_EVERY: Duration = Duration::from_secs(1);

const CANCEL_WAIT: Duration = Duration::from_secs(2);
/// How long a harness is given to end by itself once its input is closed,
/// before everything it started is killed.
const GRACE: Duration = Duration::from_secs(3);

/// Why the working folder refuses the run, if it does: not there or not
/// answering (`mount_alive`, a child process), or holding an entry the
/// profile refuses (`present`, a child process, never following a link).
/// Blocking. (Err: whether the folder itself is there, and why.)
fn folder_state(
    dir: &std::path::Path,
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

/// Run one task on an ACP harness and return the agent's reply.
pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    profile: &Profile,
) -> Result<String> {
    let workdir = super::workdir(&agent.config)
        .ok_or_else(|| anyhow!("choose a working folder for {}", agent.name))?;
    // probed in child processes first: a folder on a mount that stopped
    // answering would hold a thread for good (`mount_alive`)
    let probe = workdir.clone();
    let (refused, label) = (profile.refused_entries, profile.label);
    let folder = tokio::task::spawn_blocking(move || folder_state(&probe, refused, label))
        .await
        .unwrap_or_else(|_| Err((false, "the working folder couldn't be looked at".into())));
    if let Err((_, why)) = folder {
        bail!("{why}");
    }
    let start = start_for(agent, profile).await?;
    let _folder = started_in(&task.id, &workdir);
    let mut command = tokio::process::Command::new(&start.program);
    command
        .args(&start.args)
        .current_dir(&workdir)
        .env_clear()
        .envs(run_env(
            crate::child_env::inherited(),
            &start.env,
            profile.forbidden_env,
        ))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::child_env::own_session(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("couldn't start {}", profile.label))?;
    // what it starts is noted all the while it runs (a command left running
    // in a session of its own is orphaned the moment its parent ends —
    // looked for only at the end, it would be missed)
    let tree = std::sync::Arc::new(std::sync::Mutex::new(crate::child_env::Descendants::new(
        child.id(),
    )));
    let watching = {
        let tree = tree.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(NOTE_EVERY).await;
                let tree = tree.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(mut t) = tree.lock() {
                        t.note();
                    }
                })
                .await;
            }
        })
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        watching.abort();
        end(&mut child, None, None, tree).await;
        bail!("couldn't talk to {}", profile.label);
    };
    let mut lines = read_lines(stdout);
    let mut wire = Wire { stdin, next_id: 1 };
    let mut session = None;
    let result = converse(
        state,
        agent,
        task,
        profile,
        &mut wire,
        &mut lines,
        &mut session,
        &workdir,
    )
    .await;
    // whatever happened, it and everything it started end now
    watching.abort();
    end(&mut child, Some(wire), session.as_deref(), tree).await;
    result
}

/// ONE reader, never cancelled: whole lines (each at most LINE_BYTES) into
/// a bounded queue — it stops reading while the queue is full.
fn read_lines(stdout: tokio::process::ChildStdout) -> tokio::sync::mpsc::Receiver<String> {
    let (tx, lines) = tokio::sync::mpsc::channel::<String>(64);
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
    lines
}

/// THE END SEQUENCE, at every end of a run (its turn ended, a stop, the
/// time limit, a failure): what it started is noted while it is alive;
/// the session is cancelled and its input closed (an ACP agent then ends
/// on its own); a few seconds' grace, noting again meanwhile — a harness
/// that starts commands in sessions of their own (Codex) leaves them
/// orphaned when it ends, and only what was noted before finds them; then
/// every descendant noted, and its own group, is killed
/// (`Descendants::kill_all`), then its group (`kill_group`) — all BEFORE it
/// is waited on (`kill_group`'s rule).
async fn end(
    child: &mut tokio::process::Child,
    wire: Option<Wire>,
    session: Option<&str>,
    tree: std::sync::Arc<std::sync::Mutex<crate::child_env::Descendants>>,
) {
    let pid = child.id();
    // each look runs `ps` off the runtime, adding to what the run noted
    let noted = |tree: std::sync::Arc<std::sync::Mutex<crate::child_env::Descendants>>| async move {
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut t) = tree.lock() {
                t.note();
            }
        })
        .await;
    };
    noted(tree.clone()).await;
    if let Some(mut wire) = wire {
        if let Some(session) = session {
            let _ = tokio::time::timeout(
                CANCEL_WAIT,
                wire.send(&json!({"jsonrpc": "2.0", "method": "session/cancel",
                    "params": {"sessionId": session}})),
            )
            .await;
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
        noted(tree.clone()).await;
    }
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(mut t) = tree.lock() {
            t.kill_all();
        }
    })
    .await;
    crate::child_env::kill_group(pid);
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[allow(clippy::too_many_arguments)]
async fn converse(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    profile: &Profile,
    wire: &mut Wire,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
    session_out: &mut Option<String>,
    workdir: &std::path::Path,
) -> Result<String> {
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
    let said = answer_to(
        &watch,
        lines,
        wire,
        hello,
        HELLO_WAIT,
        profile.required_mode,
    )
    .await?;
    if said["protocolVersion"].as_u64() != Some(1) {
        bail!("it speaks ACP version {}, not 1", said["protocolVersion"]);
    }
    let new = wire
        .request(
            "session/new",
            json!({"cwd": workdir.display().to_string(), "mcpServers": []}),
        )
        .await?;
    let opened = answer_to(&watch, lines, wire, new, HELLO_WAIT, profile.required_mode).await?;
    let session = opened["sessionId"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow!("it opened no session"))?;
    *session_out = Some(session.clone());
    // THE MODE IT MUST BE IN, before anything is sent: a missing or other
    // mode ends the run here (fail closed)
    if let Some(mode) = profile.required_mode {
        mode_held(
            &opened["modes"]["currentModeId"],
            mode,
            "opened its session in",
        )?;
    }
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
        // a harness that can't choose keeps its own — but only its own
        // "no" is passed over: a stop, the time limit or a mode change ends
        // the run here
        if let Err(e) = answer_to(&watch, lines, wire, set, HELLO_WAIT, profile.required_mode).await
        {
            if e.downcast_ref::<Declined>().is_none() {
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
    // the last request Hearthloom refused: Codex offers no "no, go on" for
    // a command or an edit, only an abort, so a refusal ends its turn
    let mut refused: Option<String> = None;
    let mut calls = Calls::default();
    let ended = loop {
        let line = match watch.next_line(lines).await {
            Ok(line) => line,
            Err(e) => break Err(e),
        };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
            match message.get("id").cloned() {
                Some(id) => {
                    let params = &message["params"];
                    let call = calls.with(&params["toolCall"]);
                    let asked = decided_as(&call, profile.gives_every_diff);
                    match answer_request(&watch, task, wire, method, id, params, asked).await {
                        Ok(Some(what)) => refused = Some(what),
                        Ok(None) => {}
                        Err(e) => break Err(e),
                    }
                }
                None => {
                    if method == "session/update" {
                        let update = &message["params"]["update"];
                        // a profile's mode is kept for the whole turn: the
                        // agent reporting another ends the run at once
                        if let Some(mode) = profile.required_mode {
                            if update["sessionUpdate"].as_str() == Some("current_mode_update") {
                                if let Err(e) =
                                    mode_held(&update["currentModeId"], mode, "switched to")
                                {
                                    break Err(e);
                                }
                            }
                        }
                        calls.note(update);
                        note_update(update, &mut reply);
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
                "cancelled" => Err(match refused.take() {
                    Some(what) => anyhow!("{}", stopped_on_refusal(&what, &reply)),
                    None => anyhow!("it stopped before finishing"),
                }),
                "max_tokens" | "max_turn_requests" => Err(anyhow!(
                    "it ran out of room before finishing ({})",
                    message["result"]["stopReason"].as_str().unwrap_or("")
                )),
                other => Err(anyhow!("it ended its turn without finishing ({other:?})")),
            };
        }
    };
    // a stop or the time limit: the agent is told, briefly, before the
    // process is ended (`end`, which cancels the session first)
    ended?;
    let reply = reply.trim();
    Ok(if reply.is_empty() {
        "(it finished without a reply)".to_string()
    } else {
        reply.chars().take(RESULT_CHARS).collect()
    })
}

/// Err unless `reported` is the mode `want` — a missing one too (fail
/// closed: an ACP agent that can't take the mode asked for may fall back to
/// a looser one without saying so).
fn mode_held(reported: &Value, want: &str, did: &str) -> Result<()> {
    match reported.as_str() {
        Some(m) if m == want => Ok(()),
        Some(m) => bail!(
            "it {did} the mode {:?}, not {want:?}, so Hearthloom ended the run",
            m.chars().take(64).collect::<String>()
        ),
        None => bail!("it reported no mode, not {want:?}, so Hearthloom ended the run"),
    }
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
    required_mode: Option<&str>,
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
            } else if let Some(mode) = required_mode {
                // the mode is held while waiting too (a model choice can
                // come with a mode change)
                let update = &message["params"]["update"];
                if message["method"].as_str() == Some("session/update")
                    && update["sessionUpdate"].as_str() == Some("current_mode_update")
                {
                    mode_held(&update["currentModeId"], mode, "switched to")?;
                }
            }
            continue;
        }
        if message.get("id") == Some(&json!(id)) {
            if let Some(err) = message.get("error") {
                return Err(anyhow::Error::new(Declined(
                    err["message"].as_str().unwrap_or("an error").to_string(),
                )));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

/// The agent answered a request with an error of its own (it declined it):
/// the only failure of an optional step (choosing a model) that the run
/// goes on after — a stop, the time limit or a mode change never is one.
#[derive(Debug)]
struct Declined(String);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Declined {}

/// What the agent asks of the client during the turn: a permission is
/// decided by Hearthloom — within the run's deadline (the owner's answer can
/// take minutes; a stop is seen by `tool_permission` itself) — and nothing
/// else is offered. Says which request it refused, if it refused one.
async fn answer_request(
    watch: &Watch<'_>,
    task: &AgentTaskRow,
    wire: &mut Wire,
    method: &str,
    id: Value,
    params: &Value,
    (tool, input): (String, Value),
) -> Result<Option<String>> {
    if method != "session/request_permission" {
        wire.send(&json!({"jsonrpc": "2.0", "id": id,
            "error": {"code": -32601, "message": "not supported"}}))
            .await?;
        return Ok(None);
    }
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
    watch.check()?;
    Ok((!allowed).then(|| request_label(params, &tool)))
}

/// Why a run that ended its turn right after a refusal stopped, with what
/// it had said by then (its words, cut short): the refusal ended the task,
/// not a fault.
fn stopped_on_refusal(what: &str, reply: &str) -> String {
    let said = reply.trim();
    let mut out =
        format!("it stopped when its request ({what}) was refused: it ends its turn on a refusal");
    if !said.is_empty() {
        let cut: String = said.chars().take(REFUSAL_REPLY_CHARS).collect();
        let more = if said.chars().count() > REFUSAL_REPLY_CHARS {
            "…"
        } else {
            ""
        };
        out.push_str(&format!(". It had said: {cut}{more}"));
    }
    out
}

/// How much of what it had said a refusal's stop keeps.
const REFUSAL_REPLY_CHARS: usize = 1500;

/// A request named for the owner in one short line: its title, else the
/// tool it was decided as.
fn request_label(params: &Value, tool: &str) -> String {
    let title = params["toolCall"]["title"].as_str().unwrap_or(tool);
    let line: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(120)
        .collect();
    line.trim().to_string()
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
/// `lines`: each finding in plain words, for a harness that has more than
/// a program to find (Codex: its pinned files, its home, its sign-in).
pub async fn check(agent: &AgentRow, profile: &Profile) -> Value {
    let workdir = super::workdir(&agent.config);
    // looked at in child processes, as a run does (`folder_state`)
    let folder = match workdir.clone() {
        None => Err((false, "choose a working folder".to_string())),
        Some(dir) => {
            let (refused, label) = (profile.refused_entries, profile.label);
            tokio::task::spawn_blocking(move || folder_state(&dir, refused, label))
                .await
                .unwrap_or_else(|_| Err((false, "the working folder couldn't be looked at".into())))
        }
    };
    let workdir_ok = match &folder {
        Ok(()) => true,
        Err((there, _)) => *there,
    };
    let folder_error = folder.err().map(|(_, why)| why);
    match &profile.launch {
        Launch::OnPath {
            program, path_key, ..
        } => {
            let version = match find_program(agent, program, path_key) {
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
            let error = folder_error.or_else(|| {
                version.is_none().then(|| {
                    format!(
                        "{} isn't installed where Hearthloom can find it",
                        profile.label
                    )
                })
            });
            json!({"ok": error.is_none(), "version": version, "workdir_ok": workdir_ok, "error": error})
        }
        Launch::PinnedCodex(pins) => {
            let (_, version, found) = super::codex::check(agent, pins).await;
            let mut lines: Vec<String> = Vec::new();
            match (&workdir, &folder_error) {
                (_, Some(why)) => lines.push(why.clone()),
                (Some(dir), None) => lines.push(format!("working folder: {}", dir.display())),
                (None, None) => {}
            }
            let first_bad = found.iter().find(|l| !l.ok).map(|l| l.text.clone());
            lines.extend(found.into_iter().map(|l| l.text));
            let error = folder_error.or(first_bad);
            json!({"ok": error.is_none(), "version": version, "workdir_ok": workdir_ok,
                   "error": error, "lines": lines})
        }
    }
}
