//! The Claude Code bridge (governance depth: full). Runs `claude -p` on
//! this Mac in the folder the owner chose, with exactly two tool servers:
//! the Hearthloom record (through the agent's own scoped, read-only key)
//! and the governance endpoint, which Claude Code consults for EVERY
//! permission it would otherwise prompt for (`--permission-prompt-tool`).
//!
//! Isolation from the owner's own Claude Code setup matters: their user
//! settings may pre-allow commands (`Bash(fly deploy:*)`…) that would
//! then skip governance. So: `--setting-sources project` (the agent's
//! folder only), `--strict-mcp-config` (no other MCP servers),
//! `--permission-mode manual`, no session persistence.

use anyhow::{anyhow, Context, Result};
use hearthloom_core::store::{AgentRow, AgentTaskRow};
use serde_json::{json, Value};

use crate::AppState;

/// Where `claude` usually lives; launchd's PATH is minimal. An agent's
/// own `claude_path` names any file — on a hosted node, where only
/// reviewed code may run (`registry_client::unreviewed_install_allowed`),
/// it is ignored and only the usual places count (0.5.100).
pub fn find_claude(agent: &AgentRow) -> Result<std::path::PathBuf> {
    if let Some(path) = agent.config["claude_path"]
        .as_str()
        .filter(|p| !p.trim().is_empty())
        .filter(|_| crate::registry_client::unreviewed_install_allowed())
    {
        let path = super::expand_home(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(anyhow!("claude not found at {}", path.display()))
        };
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut candidates: Vec<std::path::PathBuf> = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .map(|d| std::path::Path::new(d).join("claude"))
        .collect();
    for extra in [
        ".local/node-arm64/bin/claude",
        ".claude/local/claude",
        ".local/bin/claude",
    ] {
        candidates.push(std::path::Path::new(&home).join(extra));
    }
    candidates.push("/usr/local/bin/claude".into());
    candidates.push("/opt/homebrew/bin/claude".into());
    candidates.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        anyhow!("Claude Code isn't installed on this Mac (no `claude` command found)")
    })
}

fn port() -> String {
    std::env::var("HEARTHLOOM_PORT").unwrap_or_else(|_| "43278".into())
}

/// How one task runs, from its agent's envelope (envelope.rs): the folder,
/// the settings file Claude Code gets with `--settings`, the secrets added
/// to `child_env::inherited()`, and whether the record's memory server is
/// offered. Separate so tests can check it without running anything.
#[derive(Debug)]
pub struct RunPlan {
    pub cwd: std::path::PathBuf,
    pub settings: Value,
    pub secrets: Vec<(String, String)>,
    /// A fetch task's temp folder variables (`TMPDIR`, `CLAUDE_CODE_TMPDIR`
    /// set to its scratch folder — envelope.rs `fetch_temp`); empty
    /// otherwise.
    pub temp_env: Vec<(String, String)>,
    pub memory: bool,
    /// A fetch task's scratch folder, made for the run and removed after.
    pub scratch: Option<std::path::PathBuf>,
    /// The envelope the settings carry and what holds of it here: what the
    /// run's calls are judged by while it runs (envelope.rs `launch`).
    pub envelope: super::envelope::Envelope,
    pub enforcement: super::envelope::Enforcement,
}

pub fn run_plan(state: &AppState, agent: &AgentRow, task: &AgentTaskRow) -> Result<RunPlan> {
    let fetch = super::envelope::is_fetch(task);
    let cwd = super::envelope::run_cwd(state, agent, task).ok_or_else(|| {
        anyhow!(
            "choose a working folder for {} on the Agents page",
            agent.name
        )
    })?;
    // a writable path that has come to lead into the data home since it was
    // checked (a link made later) is never handed to the sandbox
    let envelope = super::envelope::Envelope::of(agent)
        .for_task(task)
        .without_paths_into(state.home.root());
    let enforcement = super::envelope::enforcement(&envelope, Some(&cwd));
    // a fetch writes only in its scratch folder: only the sandbox can hold
    // its commands there, so it never starts where the sandbox can't
    if fetch && !enforcement.writes {
        return Err(anyhow!(
            "a fetch task runs only inside Claude Code's sandbox, which can't hold it here: {}",
            enforcement.notes.join(" ")
        ));
    }
    // its sandboxed commands are kept from the account's files — the home
    // folder and the other folders that hold them, credentials included —
    // by the read block its settings turn on (`fetch_reads`), which Claude
    // Code doesn't apply to them when the folder it starts in has a glob
    // character in its path: a fetch never starts in one — as written or
    // where it lands, links resolved (`glob_in_path`)
    if fetch && super::envelope::glob_in_path(&cwd) {
        return Err(anyhow!(
            "a fetch task can't run here: the path of its scratch folder ({}), or of where it \
             leads, holds *, ? or [, and Claude Code's sandbox doesn't keep its commands from \
             your files there",
            cwd.display()
        ));
    }
    let mut settings = super::envelope::run_settings(&envelope, &cwd, &enforcement);
    // the sandbox's writable temp folder goes into the scratch folder, and
    // the system's shared ones are not a fetch's to write
    let temp_env = if fetch {
        // and it reads only its scratch folder of what Hearthloom holds
        super::envelope::fetch_reads(&mut settings, state.home.root(), &cwd);
        super::envelope::fetch_temp(&mut settings, &cwd)
    } else {
        // another run's folder (a procedure runs its approved commit from
        // one) is never this run's to write
        super::envelope::deny_run_folders(&mut settings, &super::envelope::run_folders(state));
        Vec::new()
    };
    Ok(RunPlan {
        settings,
        // a fetch task's envelope names none (`for_task`)
        secrets: super::envelope::run_env(&envelope),
        temp_env,
        // a fetch task never holds the record's key: what it reads from
        // outside must not meet the record in the same run
        memory: !fetch && super::may_read_memory(state, &agent.id),
        scratch: fetch.then(|| cwd.clone()),
        cwd,
        envelope,
        enforcement,
    })
}

/// Removes a run's files when the run ends, however it ends.
struct Cleanup(Vec<std::path::PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// A run's file under the data home's `agents/` folder, 0600.
fn write_private(state: &AppState, name: &str, body: &str) -> Result<std::path::PathBuf> {
    let dir = state.home.root().join("agents");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    std::fs::write(&path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(path)
}

/// The MCP config handed to Claude Code: written 0600 for the run, then
/// removed. It holds two bearer tokens (the agent's key and the task's
/// governance token), so it never outlives the task. `memory` false: no
/// record server at all (a fetch task, or an agent cleared for none).
fn write_mcp_config(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    token: &str,
    memory: bool,
) -> Result<std::path::PathBuf> {
    let base = format!("http://127.0.0.1:{}", port());
    let mut servers = serde_json::Map::new();
    servers.insert(
        "hearthloom_gov".into(),
        json!({
            "type": "http",
            "url": format!("{base}/mcp/governance"),
            "headers": {"Authorization": format!("Bearer {token}")},
        }),
    );
    // the tool bridge (tools.rs): one more server, at the task's own
    // endpoint, when the agent is granted tool servers (never a fetch)
    if !super::tools::bridge_for(agent, task).tools.is_empty() {
        servers.insert(
            "hearthloom_tools".into(),
            json!({
                "type": "http",
                "url": format!("{base}/mcp/tools"),
                "headers": {"Authorization": format!("Bearer {token}")},
            }),
        );
    }
    // An agent cleared for none of the record gets no memory server, even
    // if a key was left behind (its key is refused anyway — clearance.rs)
    if let Some(key) = super::secret(&agent.id, "KEY")
        .filter(|_| memory && super::may_read_memory(state, &agent.id))
    {
        servers.insert(
            "hearthloom".into(),
            json!({
                "type": "http",
                "url": format!("{base}/mcp"),
                "headers": {"Authorization": format!("Bearer {key}")},
            }),
        );
    }
    write_private(
        state,
        &format!("{}.mcp.json", task.id),
        &json!({"mcpServers": servers}).to_string(),
    )
}

/// The command line (separate so tests can check it without running it).
/// `settings` is the run's own settings file: the envelope in Claude
/// Code's terms (envelope.rs `run_settings`).
pub fn command_args(
    agent: &AgentRow,
    prompt: &str,
    mcp_config: &std::path::Path,
    settings: &std::path::Path,
    skills: Option<&std::path::Path>,
) -> Vec<String> {
    let mut args = vec![
        "-p".into(),
        prompt.into(),
        // stream-json: Claude Code's events as they happen — the usage
        // readings (rate_limit_event), the tools it used, then the result
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--no-session-persistence".into(),
        "--setting-sources".into(),
        "project".into(),
        // flag settings load beside the project's and outrank them
        "--settings".into(),
        settings.display().to_string(),
        "--strict-mcp-config".into(),
        "--mcp-config".into(),
        mcp_config.display().to_string(),
        "--permission-mode".into(),
        "manual".into(),
        "--permission-prompt-tool".into(),
        "mcp__hearthloom_gov__approve".into(),
    ];
    // the run's own skills (tools.rs `skills_plugin`): a plugin folder for
    // this session only — the owner's own skills never load
    // (`--setting-sources project`)
    if let Some(dir) = skills {
        args.push("--plugin-dir".into());
        args.push(dir.display().to_string());
    }
    if let Some(model) = agent.config["model"]
        .as_str()
        .filter(|m| !m.trim().is_empty())
    {
        args.push("--model".into());
        args.push(model.into());
    }
    args
}

/// A run stopped because its Claude account reached a usage limit (or,
/// with `stop_at_cap`, the share of it the owner allows).
#[derive(Debug)]
pub struct LimitHit {
    pub account: super::claude_pool::Account,
    /// When the account can take work again.
    pub until: i64,
    /// It had used a tool that changes something before it stopped, so
    /// starting again from the top could do that twice.
    pub did_something: bool,
}

impl std::fmt::Display for LimitHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the Claude account reached its usage limit")
    }
}

impl std::error::Error for LimitHit {}

/// Tools that only look. A run that used nothing else can start again.
/// `inbox` only looks in mode `list`: reading marks messages read, and an
/// acknowledgement is recorded — a run started again from the top would
/// never be told of them (`used_tool` names those modes apart).
const LOOK_ONLY: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "LS",
    "WebFetch",
    "WebSearch",
    "TodoWrite",
    "mcp__hearthloom__search",
    "mcp__hearthloom__recall",
    "mcp__hearthloom__traverse",
    "mcp__hearthloom__inbox",
];

pub fn did_something(tools: &[String]) -> bool {
    tools.iter().any(|t| !LOOK_ONLY.contains(&t.as_str()))
}

/// A tool call as `did_something` judges it: its name, and for `inbox` in
/// any mode but `list` (the one it takes when none is given, as the server
/// reads it) the mode too — `mcp__hearthloom__inbox read` changes
/// something. A call whose input can't be read isn't taken for a look.
fn used_tool(item: &Value) -> Option<String> {
    let name = item["name"].as_str()?;
    if name != "mcp__hearthloom__inbox" {
        return Some(name.to_string());
    }
    let mode = match item.get("input") {
        Some(Value::Object(input)) => input.get("mode").and_then(|m| m.as_str()).unwrap_or("list"),
        _ => "unknown",
    };
    Some(if mode == "list" {
        name.to_string()
    } else {
        format!("{name} {mode}")
    })
}

/// Claude Code's words when an account is out ("You've hit your session
/// limit · resets 3:45pm", older "Claude AI usage limit reached|<time>").
pub fn is_limit_message(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    (t.contains("hit your") && t.contains("limit")) || t.contains("usage limit reached")
}

/// The reset time the older message carries after a `|`.
pub fn limit_reset(text: &str) -> Option<i64> {
    let (_, tail) = text.rsplit_once('|')?;
    tail.trim()
        .parse::<i64>()
        .ok()
        .filter(|t| *t > 1_000_000_000)
}

enum Stop {
    ApiKey(String),
    Cap,
}

#[derive(Default)]
struct Watch {
    stop: Option<Stop>,
    tools: Vec<String>,
    rejected: bool,
}

/// One event of Claude Code's stream, as it arrives.
fn observe(
    state: &AppState,
    seat: &super::claude_pool::Seat,
    stop_at_cap: bool,
    watch: &std::sync::Mutex<Watch>,
    event: &Value,
) {
    let mut w = watch.lock().unwrap_or_else(|p| p.into_inner());
    match event["type"].as_str() {
        // the first event, before any model call: a subscription run that
        // would bill an API key is stopped before it spends anything
        Some("system") if event["subtype"] == "init" => {
            let source = event["apiKeySource"].as_str().unwrap_or("none");
            if seat.account.is_some() && source != "none" && w.stop.is_none() {
                w.stop = Some(Stop::ApiKey(source.to_string()));
            }
        }
        Some("rate_limit_event") => {
            if let Some(account) = &seat.account {
                let now = chrono::Utc::now().timestamp();
                let info = &event["rate_limit_info"];
                let reading =
                    super::claude_pool::update_reading(state, &account.id, |r| r.absorb(info, now));
                if info["status"] == "rejected" {
                    w.rejected = true;
                }
                if stop_at_cap && w.stop.is_none() && reading.over_cap(account, now) {
                    w.stop = Some(Stop::Cap);
                }
            }
        }
        Some("assistant") => {
            for item in event["message"]["content"].as_array().into_iter().flatten() {
                if item["type"] == "tool_use" {
                    if let Some(used) = used_tool(item) {
                        w.tools.push(used);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The run's tokens into the llm_usage ledger, one row per model: a
/// subscription run at zero cost (`subscription:<model>`), the API-key
/// fallback at the model's price.
fn record_usage(
    state: &AppState,
    task: &AgentTaskRow,
    seat: &super::claude_pool::Seat,
    result: &Value,
) {
    let ms = result["duration_ms"].as_u64().unwrap_or(0);
    let status = if result["is_error"] == json!(true) {
        "error"
    } else {
        "ok"
    };
    let n = |v: &Value, k: &str| v[k].as_i64().unwrap_or(0);
    for (model, u) in result["modelUsage"].as_object().into_iter().flatten() {
        let usage = hearthloom_core::provider::Usage {
            input_tokens: n(u, "inputTokens"),
            output_tokens: n(u, "outputTokens"),
            cache_creation_tokens: n(u, "cacheCreationInputTokens"),
            cache_read_tokens: n(u, "cacheReadInputTokens"),
        };
        let model = match seat.account {
            Some(_) => format!(
                "{}{model}",
                hearthloom_core::provider::SUBSCRIPTION_MODEL_PREFIX
            ),
            None => model.clone(),
        };
        let _ = state.store.record_llm_usage(
            crate::monitor::node_kind(),
            "agent",
            Some(&task.id),
            "claude-code",
            &model,
            "agent",
            &usage,
            ms,
            status,
        );
    }
}

pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
    token: &str,
    seat: &super::claude_pool::Seat,
) -> Result<String> {
    let plan = run_plan(state, agent, task)?;
    let mut cleanup = Cleanup(Vec::new());
    if let Some(scratch) = &plan.scratch {
        std::fs::create_dir_all(scratch)?;
        cleanup.0.push(scratch.clone());
    }
    let workdir = plan.cwd.clone();
    if !workdir.is_dir() {
        return Err(anyhow!(
            "the working folder {} doesn't exist",
            workdir.display()
        ));
    }
    let claude = find_claude(agent)?;
    let config_path = write_mcp_config(state, agent, task, token, plan.memory)?;
    cleanup.0.push(config_path.clone());
    // its tool servers' scratch folders, and its skills, go with it
    cleanup.0.push(
        state
            .home
            .root()
            .join("agents")
            .join("tool-scratch")
            .join(&task.id),
    );
    let (skills, skills_left_out) = super::tools::skills_plugin(state, agent, task)?;
    if let Some(dir) = &skills {
        cleanup.0.push(dir.clone());
    }
    for why in &skills_left_out {
        tracing::info!(task = %task.id, "a skill wasn't handed to the run: {why}");
    }
    let settings_path = write_private(
        state,
        &format!("{}.settings.json", task.id),
        &plan.settings.to_string(),
    )?;
    cleanup.0.push(settings_path.clone());
    let prompt = format!("{}{}", super::preamble(agent), super::brief_for_model(task));
    let timeout = std::time::Duration::from_secs(
        agent.config["timeout_secs"]
            .as_u64()
            .unwrap_or(1800)
            .clamp(60, 86_400),
    );
    let stop_at_cap = super::claude_pool::load(state).stop_at_cap;
    // what this process gets is what its calls are judged by while it runs,
    // whatever the envelope says later (forgotten when the run ends)
    let (cwd, envelope, enforcement) = (
        plan.cwd.clone(),
        plan.envelope.clone(),
        plan.enforcement.clone(),
    );
    let launched = tokio::task::spawn_blocking(move || {
        super::envelope::Launched::new(cwd, envelope, enforcement)
    });
    let _launch = super::envelope::launch(&task.id, launched.await?);
    // never the daemon's secrets (an API key there would also be billed
    // instead of the owner's subscription): see child_env.rs. The seat
    // adds the account's Claude Code home, or the key for the fallback;
    // the envelope adds the run secrets it names, and nothing else; a
    // fetch's temp folder is its scratch folder.
    let mut command = tokio::process::Command::new(&claude);
    command
        .env_clear()
        .envs(crate::child_env::inherited())
        .envs(plan.secrets.iter().cloned())
        .envs(plan.temp_env.iter().cloned())
        .envs(seat.env())
        // a tool server's call waits on Hearthloom's decision — the owner's
        // answer can take up to 15 minutes (`tool_permission`) — then on the
        // server (`tools::CALL_WAIT`): Claude Code mustn't give up first
        .envs(
            (!super::tools::bridge_for(agent, task).tools.is_empty()).then(|| {
                (
                    "MCP_TOOL_TIMEOUT".to_string(),
                    super::tools::MCP_TOOL_TIMEOUT_MS.to_string(),
                )
            }),
        )
        .args(command_args(
            agent,
            &prompt,
            &config_path,
            &settings_path,
            skills.as_deref(),
        ))
        .current_dir(workdir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // NOTHING THE RUN STARTS OUTLIVES IT: Claude Code leads a session of
    // its own, and the commands it runs share its process group, which is
    // killed at every end — a stop, its time limit, a seat's stop, and its
    // own exit (what a command left running in the background goes too)
    crate::child_env::own_session(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", claude.display()))?;
    let pid = child.id();
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let watch = std::sync::Arc::new(std::sync::Mutex::new(Watch::default()));
    let reader = {
        let (state, seat, watch) = (state.clone(), seat.clone(), watch.clone());
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            // the stream can be long (tool results): keep its tail, which
            // ends with the result
            let mut tail = std::collections::VecDeque::new();
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(event) = serde_json::from_str::<Value>(&line) {
                    observe(&state, &seat, stop_at_cap, &watch, &event);
                }
                tail.push_back(line);
                if tail.len() > 40 {
                    tail.pop_front();
                }
            }
            tail.into_iter().collect::<Vec<_>>().join("\n").into_bytes()
        })
    };
    let errs = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut err = Vec::new();
        let _ = stderr.read_to_end(&mut err).await;
        err
    });
    let started = std::time::Instant::now();
    // the run and everything it started
    let end = |child: &mut tokio::process::Child| {
        crate::child_env::kill_group(pid);
        child.start_kill()
    };
    let status = loop {
        // ended? asked WITHOUT waiting on it: until it is waited on, its pid
        // — and its group's id — stay its own
        let ended = match crate::child_env::ended_unreaped(pid) {
            Ok(ended) => ended,
            Err(e) => {
                let _ = end(&mut child);
                let _ = child.wait().await;
                return Err(e.into());
            }
        };
        if ended {
            // it ended on its own: what it left running in its group goes
            // with it (and so can't hold its output open below) — signalled
            // BEFORE it is waited on, never after (`kill_group`)
            crate::child_env::kill_group(pid);
            break Some(child.wait().await?);
        }
        if started.elapsed() > timeout {
            let _ = end(&mut child);
            let _ = child.wait().await;
            break None;
        }
        // stopped from the UI (or its agent stopped) → stop the process and
        // every process it started
        if !matches!(state.store.agent_task(&task.id), Ok(Some(t)) if t.status == "running") {
            let _ = end(&mut child);
            let _ = child.wait().await;
            let _ = std::fs::remove_file(&config_path);
            return Err(anyhow!("stopped"));
        }
        let stop = watch.lock().unwrap_or_else(|p| p.into_inner()).stop.take();
        match stop {
            Some(Stop::ApiKey(source)) => {
                let _ = end(&mut child);
                let _ = child.wait().await;
                let _ = std::fs::remove_file(&config_path);
                return Err(anyhow!(
                    "Claude Code was about to bill an API key ({source}) instead of {}; \
                     it was stopped before it spent anything",
                    seat.label()
                ));
            }
            Some(Stop::Cap) => {
                let _ = end(&mut child);
                let _ = child.wait().await;
                let _ = std::fs::remove_file(&config_path);
                let account = seat.account.clone().expect("a cap stop has an account");
                let now = chrono::Utc::now().timestamp();
                let until = super::claude_pool::reading(state, &account.id)
                    .windows
                    .values()
                    .map(|w| w.resets_at)
                    .max()
                    .unwrap_or(now + 3600);
                let tools = watch
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .tools
                    .clone();
                return Err(LimitHit {
                    account,
                    until,
                    did_something: did_something(&tools),
                }
                .into());
            }
            None => {}
        }
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    };
    // its group was ended before it was waited on, whichever way it ended:
    // never signalled again now that its pid is free
    let _ = std::fs::remove_file(&config_path);
    let out = reader.await.unwrap_or_default();
    let err = errs.await.unwrap_or_default();
    let Some(status) = status else {
        return Err(anyhow!(
            "it ran past its time limit ({}s) and was stopped",
            timeout.as_secs()
        ));
    };
    let result: Value = String::from_utf8_lossy(&out)
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["type"] == "result")
        .unwrap_or(Value::Null);
    record_usage(state, task, seat, &result);
    let parsed = parse_result(&out, &err, status.success());
    if let (Err(e), Some(account)) = (&parsed, &seat.account) {
        let (rejected, tools) = {
            let w = watch.lock().unwrap_or_else(|p| p.into_inner());
            (w.rejected, w.tools.clone())
        };
        let text = format!("{e:#}");
        if rejected || is_limit_message(&text) {
            let until = super::claude_pool::exhausted(state, account, limit_reset(&text));
            return Err(LimitHit {
                account: account.clone(),
                until,
                did_something: did_something(&tools),
            }
            .into());
        }
    }
    parsed
}

/// The result event (the stream's last line; `json` output prints only it).
pub fn parse_result(out: &[u8], err: &[u8], exited_ok: bool) -> Result<String> {
    let text = String::from_utf8_lossy(out);
    // only the result event counts: in a stream, the last line can be any
    // event (a run that died mid-way ends on a tool call or a reading)
    let is_result = |v: &Value| v["type"] == "result";
    let parsed: Option<Value> = text
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(is_result)
        .or_else(|| {
            serde_json::from_str::<Value>(text.trim())
                .ok()
                .filter(is_result)
        });
    match parsed {
        Some(v)
            if v["is_error"] == json!(true)
                || v["subtype"].as_str().is_some_and(|s| s != "success") =>
        {
            Err(anyhow!(
                "{}",
                v["result"]
                    .as_str()
                    .unwrap_or("Claude Code reported an error")
            ))
        }
        Some(v) => Ok(v["result"].as_str().unwrap_or("(no summary)").to_string()),
        // a stream with no result event: nothing to report as its answer
        None if exited_ok && text.trim_start().starts_with('{') => Ok("(no summary)".into()),
        None if exited_ok => Ok(text.trim().chars().take(20_000).collect()),
        None => Err(anyhow!(
            "Claude Code failed: {}",
            String::from_utf8_lossy(err)
                .trim()
                .chars()
                .take(600)
                .collect::<String>()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_is_isolated_from_the_owners_settings() {
        let agent = AgentRow {
            id: "ag_1".into(),
            name: "Code".into(),
            harness: "claude_code".into(),
            config: json!({"model": "claude-sonnet-5-5"}),
            secret_name: None,
            key_id: None,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let args = command_args(
            &agent,
            "do it",
            std::path::Path::new("/tmp/x.json"),
            std::path::Path::new("/tmp/s.json"),
            Some(std::path::Path::new("/tmp/skills")),
        );
        let joined = args.join(" ");
        for must in [
            "--setting-sources project",
            "--settings /tmp/s.json",
            "--strict-mcp-config",
            "--permission-mode manual",
            "--permission-prompt-tool mcp__hearthloom_gov__approve",
            "--no-session-persistence",
            "--model claude-sonnet-5-5",
            "--plugin-dir /tmp/skills",
        ] {
            assert!(joined.contains(must), "{must} missing from {joined}");
        }
        assert!(!joined.contains("skip-permissions") && !joined.contains("bypass"));
    }

    /// The bridge end to end, against a stand-in `claude` that prints a
    /// scripted stream: the account it ran on, the readings it reported,
    /// a limit hit before and after it changed something, an API key it
    /// would have billed, and the ledger row.
    #[tokio::test]
    async fn test_a_run_on_a_pooled_account() {
        use super::super::claude_pool::{self, Account, Seat};
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        // a secret in the daemon's environment must not reach the run
        std::env::set_var("HEARTHLOOM_TEST_SECRET_POOL", "leaked");
        let actor = hearthloom_core::Actor::new("human:test");
        let fake = |name: &str, body: &str| {
            let path = tmp.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let init = |source: &str| {
            format!(r#"echo '{{"type":"system","subtype":"init","apiKeySource":"{source}"}}'"#)
        };
        let tool = |name: &str| {
            format!(
                r#"echo '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"{name}"}}]}}}}'"#
            )
        };
        let rate = |status: &str, u: f64| {
            format!(
                r#"echo '{{"type":"rate_limit_event","rate_limit_info":{{"status":"{status}","resetsAt":4102444800,"unifiedWindows":{{"seven_day":{{"utilization":{u},"resetsAt":4102444800}}}}}}}}'"#
            )
        };
        let limit = concat!(
            "cat <<'EOF'\n",
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit · resets 3:45pm"}"#,
            "\nEOF\nexit 1"
        );
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let account = Account {
            id: "ca_test".into(),
            label: "work".into(),
            cap_5h: 100,
            cap_7d: 100,
            enabled: true,
            models: vec![],
        };
        let seat = Seat {
            config_dir: Some(tmp.path().join("acct")),
            account: Some(account.clone()),
            api_key: None,
        };
        let run_with = |script: std::path::PathBuf| {
            let state = state.clone();
            let actor = actor.clone();
            let seat = seat.clone();
            let workdir = workdir.clone();
            async move {
                let agent = state
                    .store
                    .save_agent(
                        &actor,
                        None,
                        &hearthloom_core::store::AgentIn {
                            name: "Desk hand".into(),
                            harness: "claude_code".into(),
                            config: json!({"workdir": workdir, "claude_path": script}),
                            enabled: Some(true),
                        },
                    )
                    .unwrap();
                let task = state
                    .store
                    .create_agent_task(
                        &actor,
                        None,
                        Some(&agent.id),
                        "do it",
                        "do it",
                        &[],
                        None,
                        false,
                    )
                    .unwrap();
                state
                    .store
                    .set_agent_task_status(&actor, &task.id, "running", None, None, None)
                    .unwrap();
                run(&state, &agent, &task, "tok", &seat).await
            }
        };

        // 1. a good run: on the account's own Claude Code home, no secret,
        //    its reading kept, its tokens in the ledger at no cost
        let result_line = concat!(
            "cat <<EOF\n",
            r#"{"type":"result","subtype":"success","is_error":false,"#,
            r#""result":"dir=${CLAUDE_CONFIG_DIR:-none} secret=${HEARTHLOOM_TEST_SECRET_POOL:-unset}","#,
            r#""duration_ms":5,"modelUsage":{"claude-sonnet-5-5":{"inputTokens":10,"outputTokens":3}}}"#,
            "\nEOF"
        );
        let ok = fake(
            "ok.sh",
            &[
                init("none"),
                rate("allowed", 0.42),
                tool("Read"),
                result_line.to_string(),
            ]
            .join("\n"),
        );
        let text = run_with(ok).await.unwrap();
        assert!(
            text.contains(&format!("dir={}", tmp.path().join("acct").display())),
            "{text}"
        );
        assert!(
            text.ends_with("secret=unset"),
            "the daemon's secrets stay out: {text}"
        );
        let reading = claude_pool::reading(&state, "ca_test");
        assert_eq!(reading.windows["seven_day"].utilization, 0.42);
        let usage = state.store.llm_usage_since("2000-01-01", 50).unwrap();
        assert!(
            usage.to_string().contains("subscription:claude-sonnet-5-5"),
            "{usage}"
        );

        // 2. out of usage after only looking: can start again
        let looked = fake(
            "looked.sh",
            &[
                init("none"),
                tool("Grep"),
                rate("rejected", 1.0),
                limit.to_string(),
            ]
            .join("\n"),
        );
        let err = run_with(looked).await.unwrap_err();
        let hit = err.downcast_ref::<LimitHit>().expect("a limit hit");
        assert!(!hit.did_something);
        assert!(claude_pool::reading(&state, "ca_test")
            .exhausted_until
            .is_some());

        // 3. out of usage after changing something: must not start again
        let changed = fake(
            "changed.sh",
            &[init("none"), tool("Bash"), limit.to_string()].join("\n"),
        );
        let err = run_with(changed).await.unwrap_err();
        assert!(
            err.downcast_ref::<LimitHit>()
                .expect("a limit hit")
                .did_something
        );

        // 4. about to bill an API key on a subscription seat: stopped first
        let keyed = fake(
            "keyed.sh",
            &[init("ANTHROPIC_API_KEY"), "sleep 20".to_string()].join("\n"),
        );
        let err = run_with(keyed).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("about to bill an API key"),
            "{err:#}"
        );
        std::env::remove_var("HEARTHLOOM_TEST_SECRET_POOL");
    }

    /// A RUN THAT READ OR ACKNOWLEDGED A MESSAGE CHANGED SOMETHING: out of
    /// usage after `inbox` in mode `list` (or none) it only looked and can
    /// start again; after `inbox` read or acknowledge — messages marked
    /// read, an acknowledgement recorded — or an inbox call whose input
    /// can't be read, it must not.
    #[tokio::test]
    async fn test_a_run_that_read_or_acknowledged_messages_is_never_started_again() {
        use super::super::claude_pool::{Account, Seat};
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        let actor = hearthloom_core::Actor::new("human:test");
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let seat = Seat {
            config_dir: Some(tmp.path().join("acct")),
            account: Some(Account {
                id: "ca_test".into(),
                label: "work".into(),
                cap_5h: 100,
                cap_7d: 100,
                enabled: true,
                models: vec![],
            }),
            api_key: None,
        };
        let limit = concat!(
            "cat <<'EOF'\n",
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit · resets 3:45pm"}"#,
            "\nEOF\nexit 1"
        );
        for (n, input, changed) in [
            (1, Some(json!({})), false),
            (2, Some(json!({"mode": "list", "unread": true})), false),
            (3, Some(json!({"mode": "read", "id": "msg_1"})), true),
            (4, Some(json!({"mode": "acknowledge", "id": "msg_1"})), true),
            (5, None, true),
        ] {
            let mut call = json!({"type": "tool_use", "name": "mcp__hearthloom__inbox"});
            if let Some(input) = input {
                call["input"] = input;
            }
            let event = json!({"type": "assistant", "message": {"content": [call]}});
            let script = tmp.path().join(format!("inbox{n}.sh"));
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho '{}'\necho '{event}'\n{limit}\n",
                    json!({"type": "system", "subtype": "init", "apiKeySource": "none"})
                ),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let agent = state
                .store
                .save_agent(
                    &actor,
                    None,
                    &hearthloom_core::store::AgentIn {
                        name: format!("Desk hand {n}"),
                        harness: "claude_code".into(),
                        config: json!({"workdir": workdir, "claude_path": script}),
                        enabled: Some(true),
                    },
                )
                .unwrap();
            let task = state
                .store
                .create_agent_task(
                    &actor,
                    None,
                    Some(&agent.id),
                    "do it",
                    "do it",
                    &[],
                    None,
                    false,
                )
                .unwrap();
            state
                .store
                .set_agent_task_status(&actor, &task.id, "running", None, None, None)
                .unwrap();
            let err = run(&state, &agent, &task, "tok", &seat).await.unwrap_err();
            let hit = err.downcast_ref::<LimitHit>().expect("a limit hit");
            assert_eq!(hit.did_something, changed, "{event}");
        }
    }

    #[test]
    fn test_parse_result() {
        // a stream that never reached its result is not a success
        let cut = b"{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"rate_limit_event\"}";
        assert!(parse_result(cut, b"killed", false).is_err());
        let ok = br#"{"type":"result","subtype":"success","is_error":false,"result":"Wrote the summary."}"#;
        assert_eq!(parse_result(ok, b"", true).unwrap(), "Wrote the summary.");
        let bad =
            br#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"ran out"}"#;
        assert!(parse_result(bad, b"", false).is_err());
        assert!(parse_result(b"", b"auth required", false)
            .unwrap_err()
            .to_string()
            .contains("auth required"));
    }
}
