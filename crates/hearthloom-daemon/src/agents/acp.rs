//! THE ACP WIRE: one session and one turn with a harness that speaks the
//! Agent Client Protocol (JSON-RPC over stdio: `initialize`, `session/new`,
//! `session/prompt`, the agent asking `session/request_permission`), with
//! Hearthloom as the client (`converse`). One profile today: Antigravity's
//! `agy acp`, which has a runner and a guard of its own (agy_app.rs).
//!
//! What `converse` holds for every harness:
//! - each permission it asks for is its guard's to decide (`Guard`), and is
//!   answered with the agent's own once-only option, never "always"
//!   (`option_for`);
//! - a profile's session MODE (`required_mode`): the run ends before the
//!   prompt unless `session/new` reports it, and as soon as another is;
//! - the client offers no file or terminal methods of its own;
//! - only a turn the agent ended itself is a finished task, and its guard
//!   can still say that it isn't (`finished`);
//! - a stop and the time limit are seen at every step (stdio.rs `Watch`).
//!
//! THE PLAIN WAY (`run`, `Asks`, `Calls`, `judge`) is for a harness that has
//! no more than the protocol: no envelope, no second key, its calls decided
//! by what the request says alone, under the kind the agent gives them
//! (`acp:<kind>:<tool>`), its tasks tainted from the start. Antigravity and
//! Codex both began there. Nothing in the catalog runs that way now; it is
//! kept, with its tests, for the next harness, and is the only part of this
//! file the daemon itself doesn't reach.
#![cfg_attr(not(test), allow(dead_code))]

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use hearthloom_core::store::{AgentRow, AgentTaskRow};

use super::stdio::{
    files_card, folder_state, run_env, time_limit, unique, Running, Start, Watch, Wire, FILES,
};
use crate::AppState;

/// How one ACP harness is started and held.
pub struct Profile {
    /// What the Agents page and its errors call it.
    pub label: &'static str,
    /// How the plain way (`run`) starts it. None: it has a runner of its own.
    pub launch: Option<Launch>,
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
    /// Arguments (compared without case or punctuation, wherever they are in
    /// the call's input) that take a call out of the harness's sandbox: a
    /// call that sets one is refused before any policy.
    pub refused_args: &'static [&'static str],
    /// It gives a diff for every file it changes, before it asks: an edit
    /// it asks about without one is refused (`decided_as`).
    pub gives_every_diff: bool,
    /// Environment names the harness is never given, whatever adds them.
    pub forbidden_env: &'static [&'static str],
}

/// How its process is started: a program found on the PATH (or by the
/// agent's `path_key` setting, an absolute path), with fixed arguments.
pub struct Launch {
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub path_key: &'static str,
}

/// Antigravity's ACP server. Its program and arguments are agy.rs's, and its
/// calls are decided by agy_app.rs before they are judged here.
pub const ANTIGRAVITY: Profile = Profile {
    label: "Antigravity",
    launch: None,
    // it asks before every action; `auto` and the rest don't
    required_mode: Some("default"),
    refused_entries: &[],
    unsandboxed_kinds: &[],
    unsandboxed_note: "",
    refused_tools: &[],
    // the model's own switches on a command (`run_command`): out of the
    // sandbox, and a command that outlives its turn
    refused_args: &["BypassSandbox", "IsDaemon"],
    gives_every_diff: false,
    forbidden_env: &[],
};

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
fn start_for(agent: &AgentRow, profile: &Profile) -> Result<Start> {
    let launch = profile
        .launch
        .as_ref()
        .ok_or_else(|| anyhow!("{} has a runner of its own", profile.label))?;
    Ok(Start {
        program: find_program(agent, launch.program, launch.path_key)?,
        args: launch.args.iter().map(|a| a.to_string()).collect(),
        env: Vec::new(),
    })
}

/// How a call an ACP harness asks about is judged where its profile says
/// more than its kind (`classify_tool`'s `acp:` arm): refused outright
/// (`refused_tools`), or a kind whose approval runs outside the harness's
/// sandbox — decided as `other`, the card saying so (`unsandboxed_kinds`).
/// A call that changes files is held to the files it names too
/// (`envelope::judge_edit`), under every class that applies. None: by its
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
    #[cfg(test)]
    let of_test = judged_by().lock().unwrap().get(&task.id).copied();
    #[cfg(not(test))]
    let of_test: Option<&'static Profile> = None;
    let profile = match started {
        _ if of_test.is_some() => of_test,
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
            lands: Vec::new(),
        });
    };
    let (kind, name) = rest.split_once(':').unwrap_or((rest, ""));
    let said = judge_with(profile, kind, name);
    if said.as_ref().is_some_and(|j| j.refuse.is_some()) {
        return said;
    }
    if sets_one(input, profile.refused_args, 0) {
        return Some(super::envelope::Judgement {
            classes: vec!["other"],
            why: None,
            refuse: Some(format!(
                "{} asked to run this outside its sandbox, which Hearthloom never allows",
                profile.label
            )),
            lands: Vec::new(),
        });
    }
    let Some(files) = input.get(FILES) else {
        return said;
    };
    // a call that changes files is held to the files it names as well, and
    // decided under every class that applies, whatever kind it gives
    let whole = kind == "delete" || kind == "move";
    let bounds = super::envelope::Bounds {
        folder: run_folder(&task.id),
        ..Default::default()
    };
    let mut edit = super::envelope::judge_edit(state, &bounds, files, whole);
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

/// Tests: runs judged by a profile no catalog entry has.
#[cfg(test)]
fn judged_by() -> &'static std::sync::Mutex<std::collections::HashMap<String, &'static Profile>> {
    static RUNS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, &'static Profile>>,
    > = std::sync::OnceLock::new();
    RUNS.get_or_init(Default::default)
}

#[cfg(test)]
pub(crate) fn judged_by_for_test(task_id: &str, profile: &'static Profile) {
    judged_by()
        .lock()
        .unwrap()
        .insert(task_id.to_string(), profile);
}

/// The folder each ACP run was STARTED in, as written and where it led then,
/// by its task: what its edits are held to while it runs, whatever the
/// agent's setting says by then and wherever a link leads.
type Folders = std::collections::HashMap<String, (PathBuf, PathBuf)>;

fn run_folders() -> &'static std::sync::Mutex<Folders> {
    static RUNS: std::sync::OnceLock<std::sync::Mutex<Folders>> = std::sync::OnceLock::new();
    RUNS.get_or_init(Default::default)
}

fn run_folder(task_id: &str) -> Option<(PathBuf, PathBuf)> {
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

/// Record the folder a run is started in (`run`, before it starts it). None
/// when Hearthloom can't tell where that is. Blocking: it is walked in a
/// child process.
pub fn started_in(task_id: &str, folder: &std::path::Path) -> Option<RunFolder> {
    let at = super::envelope::root_at(folder)?;
    let mut runs = run_folders().lock().unwrap_or_else(|p| p.into_inner());
    runs.insert(task_id.to_string(), (folder.to_path_buf(), at));
    Some(RunFolder(task_id.to_string()))
}

/// A name without its case and punctuation.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether a call's input sets one of `names` to anything but false or null,
/// at any depth; one nested too deep to read counts as setting it. A card's
/// field carries the argument's name after a word of ours (`files_card`), so
/// a name is matched by its end.
pub fn sets_one(input: &Value, names: &[&str], depth: usize) -> bool {
    if names.is_empty() {
        return false;
    }
    match input {
        Value::Object(_) | Value::Array(_) if depth > ARGS_DEPTH => true,
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let key = squash(key);
            let off = matches!(value, Value::Null | Value::Bool(false));
            (!off && names.iter().any(|n| key.ends_with(&squash(n))))
                || sets_one(value, names, depth + 1)
        }),
        Value::Array(items) => items.iter().any(|i| sets_one(i, names, depth + 1)),
        _ => false,
    }
}

/// `judge` for a known profile: the call's kind and tool name as decided
/// (`decided_as`).
pub fn judge_with(profile: &Profile, kind: &str, name: &str) -> Option<super::envelope::Judgement> {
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
            lands: Vec::new(),
        });
    }
    if profile.unsandboxed_kinds.contains(&kind) {
        return Some(super::envelope::Judgement {
            classes: vec!["other"],
            why: Some(profile.unsandboxed_note.to_string()),
            refuse: None,
            lands: Vec::new(),
        });
    }
    None
}

/// Kinds that change files.
const EDIT_KINDS: &[&str] = &["edit", "delete", "move"];

/// The most tool calls of a turn kept until they are asked about (`Calls`),
/// and the most parts (diffs, places) of one.
const CALLS_KEPT: usize = 64;
const CALL_PARTS: usize = 400;

/// WHAT THE AGENT SAID OF EACH CALL BEFORE ASKING ABOUT IT. A permission
/// request may carry less than the `tool_call` update before it: one
/// adapter (Codex's) gives an edit's diffs — and where a renamed file goes — only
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
/// (Codex's adapter), and a card without it would ask the owner to approve an edit of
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
    (tool, files_card(files, &diffs, args))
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
    let start = start_for(agent, profile)?;
    let (id, at) = (task.id.clone(), workdir.clone());
    let _folder = tokio::task::spawn_blocking(move || started_in(&id, &at))
        .await?
        .ok_or_else(|| {
            anyhow!(
                "Hearthloom can't tell where {} leads, so the run isn't started",
                workdir.display()
            )
        })?;
    let env = run_env(
        crate::child_env::inherited(),
        &start.env,
        profile.forbidden_env,
    );
    let mut running = Running::start(&start, &workdir, env, profile.label).await?;
    let watch = Watch::new(state, &task.id, time_limit(agent));
    let mut session = None;
    let opening = Opening {
        cwd: workdir,
        servers: json!([]),
        prompt: format!("{}{}", super::preamble(agent), super::brief_for_model(task)),
        model: model_of(agent),
        needs_model: false,
    };
    let mut guard = Asks {
        watch: &watch,
        task,
        every_diff: profile.gives_every_diff,
        calls: Calls::default(),
    };
    let result = converse(
        &watch,
        profile,
        &mut running.wire,
        &mut running.lines,
        &mut session,
        opening,
        &mut guard,
    )
    .await;
    // whatever happened, it and everything it started end now
    let goodbye = session.map(|session| {
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}})
    });
    running.end(goodbye).await;
    result
}

/// The model an agent is set to, if any.
pub fn model_of(agent: &AgentRow) -> Option<String> {
    agent.config["model"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
}

/// How a session is opened, and what it is asked.
pub struct Opening {
    /// Where it starts.
    pub cwd: PathBuf,
    /// The MCP servers it is handed.
    pub servers: Value,
    pub prompt: String,
    pub model: Option<String>,
    /// A model the harness doesn't have ends the run; otherwise it keeps its
    /// own.
    pub needs_model: bool,
}

/// What a guard is waited on for.
pub type Later<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// WHO DECIDES WHILE THE TURN GOES ON. The conversation (`converse`) is the
/// same for every harness that speaks ACP; what a permission it asks for is
/// held to is its guard's: `Asks` here, by what the request says alone, or
/// Antigravity's own (agy_app.rs), which also needs its hook's word.
pub trait Guard: Send {
    /// The session is open and in the mode it must be; nothing was sent yet.
    fn opened(&mut self, _opened: &Value) {}
    /// It asks for a permission: yes or no. Err ends the run.
    fn asked<'a>(&'a mut self, params: &'a Value) -> Later<'a, Result<bool>>;
    /// Something it says of its turn. Err ends the run.
    fn heard<'a>(&'a mut self, update: &'a Value) -> Later<'a, Result<()>>;
    /// Nothing was heard for `QUIET` (true), or something was again (false).
    fn quiet(&mut self, _quiet: bool) {}
    /// It says it finished: does that count? (`reply`: what it said.)
    fn finished(&mut self, _result: &Value, _reply: &str) -> Result<()> {
        Ok(())
    }
}

/// How long nothing may be heard before the guard is told.
pub const QUIET: Duration = Duration::from_secs(30);

/// Decides by the request alone, with what was said of the call before.
struct Asks<'a> {
    watch: &'a Watch<'a>,
    task: &'a AgentTaskRow,
    every_diff: bool,
    calls: Calls,
}

impl Guard for Asks<'_> {
    fn asked<'a>(&'a mut self, params: &'a Value) -> Later<'a, Result<bool>> {
        Box::pin(async move {
            let call = self.calls.with(&params["toolCall"]);
            let (tool, input) = decided_as(&call, self.every_diff);
            let decided = tokio::time::timeout_at(
                self.watch.deadline,
                super::tool_permission(self.watch.state, &self.task.id, &tool, &input),
            )
            .await;
            match decided {
                Ok((allowed, _why)) => Ok(allowed),
                Err(_) => {
                    self.watch.check()?;
                    Ok(false)
                }
            }
        })
    }

    fn heard<'a>(&'a mut self, update: &'a Value) -> Later<'a, Result<()>> {
        self.calls.note(update);
        Box::pin(async { Ok(()) })
    }
}

/// Send the agent a request; its id.
async fn ask(wire: &mut Wire, method: &str, params: Value) -> Result<u64> {
    let id = wire.id();
    wire.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
        .await?;
    Ok(id)
}

async fn hello(
    watch: &Watch<'_>,
    profile: &Profile,
    wire: &mut Wire,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
) -> Result<()> {
    let id = ask(
        wire,
        "initialize",
        json!({"protocolVersion": 1, "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false}}),
    )
    .await?;
    let said = answer_to(watch, lines, wire, id, HELLO_WAIT, profile.required_mode).await?;
    if said["protocolVersion"].as_u64() != Some(1) {
        bail!("it speaks ACP version {}, not 1", said["protocolVersion"]);
    }
    Ok(())
}

async fn open(
    watch: &Watch<'_>,
    profile: &Profile,
    wire: &mut Wire,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
    cwd: &std::path::Path,
    servers: &Value,
) -> Result<Value> {
    let new = ask(
        wire,
        "session/new",
        json!({"cwd": cwd.display().to_string(), "mcpServers": servers}),
    )
    .await?;
    answer_to(watch, lines, wire, new, HELLO_WAIT, profile.required_mode).await
}

/// One session and one turn: hello, the session, its mode, its model, the
/// prompt, and the turn to its end.
pub async fn converse(
    watch: &Watch<'_>,
    profile: &Profile,
    wire: &mut Wire,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
    session_out: &mut Option<String>,
    opening: Opening,
    guard: &mut dyn Guard,
) -> Result<String> {
    hello(watch, profile, wire, lines).await?;
    let opened = open(watch, profile, wire, lines, &opening.cwd, &opening.servers).await?;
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
    guard.opened(&opened);
    if let Some(model) = opening.model {
        let set = ask(
            wire,
            "session/set_model",
            json!({"sessionId": session, "modelId": model}),
        )
        .await?;
        // a harness that can't choose keeps its own — but only its own
        // "no" is passed over: a stop, the time limit or a mode change ends
        // the run here
        if let Err(e) = answer_to(watch, lines, wire, set, HELLO_WAIT, profile.required_mode).await
        {
            match e.downcast_ref::<Declined>() {
                Some(Declined(why)) if opening.needs_model => bail!(
                    "{} doesn't take the model this agent is set to ({model}): {why}",
                    profile.label
                ),
                Some(_) => {}
                None => return Err(e),
            }
        }
    }

    let turn = ask(
        wire,
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": opening.prompt}]}),
    )
    .await?;
    let mut reply = String::new();
    // the last request Hearthloom refused: an agent may offer no "no, go on" for
    // a command or an edit, only an abort, so a refusal ends its turn
    let mut refused: Option<String> = None;
    let ended = loop {
        let line = match tokio::time::timeout(QUIET, watch.next_line(lines)).await {
            Ok(Ok(line)) => line,
            Ok(Err(e)) => break Err(e),
            Err(_) => {
                guard.quiet(true);
                continue;
            }
        };
        guard.quiet(false);
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
            match message.get("id").cloned() {
                Some(id) => {
                    match answer_request(watch, wire, method, id, &message["params"], guard).await {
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
                        if let Err(e) = guard.heard(update).await {
                            break Err(e);
                        }
                        note_update(update, &mut reply);
                    }
                }
            }
            continue;
        }
        if message.get("id") == Some(&json!(turn)) {
            if let Some(err) = message.get("error") {
                break Err(anyhow::Error::new(Declined(
                    err["message"]
                        .as_str()
                        .unwrap_or("it refused the task")
                        .to_string(),
                )));
            }
            // only a turn it ended itself is a finished task
            break match message["result"]["stopReason"].as_str().unwrap_or("") {
                "end_turn" => guard.finished(&message["result"], &reply),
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

/// The agent's program answered with an error of its own (it declined a
/// request, or its turn failed), in ITS words, none of Hearthloom's nor its
/// model's. Of an optional step (choosing a model), the only failure the run
/// goes on after — a stop, the time limit or a mode change never is one.
#[derive(Debug)]
pub struct Declined(pub String);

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
    wire: &mut Wire,
    method: &str,
    id: Value,
    params: &Value,
    guard: &mut dyn Guard,
) -> Result<Option<String>> {
    if method != "session/request_permission" {
        wire.send(&json!({"jsonrpc": "2.0", "id": id,
            "error": {"code": -32601, "message": "not supported"}}))
            .await?;
        return Ok(None);
    }
    let allowed = guard.asked(params).await?;
    let outcome = match option_for(&params["options"], allowed) {
        Some(option) => json!({"outcome": "selected", "optionId": option}),
        None => json!({"outcome": "cancelled"}),
    };
    wire.send(&json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}))
        .await?;
    // a stop seen while the owner was asked ends the run now
    watch.check()?;
    Ok((!allowed).then(|| request_label(&params["toolCall"])))
}

/// Why a run that ended its turn right after a refusal stopped, with what
/// it had said by then (its words, cut short): the refusal ended the task,
/// not a fault.
pub fn stopped_on_refusal(what: &str, reply: &str) -> String {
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

/// A call it asked about, named for the owner in one short line: its title,
/// else the tool it was decided as.
pub fn request_label(call: &Value) -> String {
    let tool;
    let title = match call["title"].as_str() {
        Some(title) => title,
        None => {
            tool = decided_as(call, false).0;
            &tool
        }
    };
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

/// Hello and a session in the mode it must be, then nothing more: what an
/// agent's test asks to see that its sign-in works.
pub async fn open_only(
    state: &AppState,
    profile: &Profile,
    wire: &mut Wire,
    lines: &mut tokio::sync::mpsc::Receiver<String>,
    cwd: &std::path::Path,
) -> Result<()> {
    let watch = Watch::of_no_task(state, HELLO_WAIT * 2);
    hello(&watch, profile, wire, lines).await?;
    let opened = open(&watch, profile, wire, lines, cwd, &json!([])).await?;
    if let Some(mode) = profile.required_mode {
        mode_held(
            &opened["modes"]["currentModeId"],
            mode,
            "opened its session in",
        )?;
    }
    Ok(())
}
