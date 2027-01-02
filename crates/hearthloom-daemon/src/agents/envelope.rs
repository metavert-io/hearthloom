//! CAPABILITY ENVELOPES (v75). A Claude Code agent is governed by the
//! ENVIRONMENT it runs in, not by tool names: one `Bash` call can browse,
//! spend or send, so approvals cover what crosses the environment's
//! boundary. Each Claude Code agent has a node-local envelope (in its
//! config, `ENVELOPE_KEY`; it travels when the agent moves, so a move never
//! widens it):
//!
//! - the working folder (`config.workdir`, read only through
//!   `agents::workdir`) and the further paths it may write (`write_paths`);
//! - network: `none`, `allowlist` (`hosts`) or `open`;
//! - which of the node's run secrets reach the run, by name (`secrets`,
//!   default none) — each sealed in .env.sealed as
//!   `HEARTHLOOM_RUN_SECRET_<NAME>` and handed to the run as `<NAME>`;
//! - whether Claude Code's own sandbox is on (`sandbox`).
//!
//! ENFORCED IN THE BRIDGE with Claude Code's own mechanisms: a per-run
//! settings file passed with `--settings` (`run_settings`: the sandbox,
//! its writable paths and allowed hosts, `autoAllowBashIfSandboxed: false`
//! so a sandboxed command still asks Hearthloom, `allowUnsandboxedCommands:
//! false`, deny rules for WebFetch/WebSearch when the network is `none`),
//! beside the existing `--setting-sources project --strict-mcp-config
//! --permission-prompt-tool …`; and the run's environment built from
//! `child_env::inherited()` plus only the named secrets (`run_env`).
//!
//! JUDGED BY THE ENVELOPE (`judge`): a `Bash` call is read as plain words
//! (core `plain_command_words`: no metacharacters, pipes, chaining or
//! substitution). One that stays inside the envelope and is one of the
//! charter's read commands, the whole command word for word, is `read` (a
//! word past an entry could make it write — an option, an output file, a
//! subcommand's operand — so an entry is never a prefix); anything else is
//! `files` (it may write), plus
//! `web` when it could reach a host the envelope doesn't allow, plus `other`
//! when it asks to leave the sandbox. The decision is the strictest over
//! those classes (`decide_all`), so nothing is judged more loosely than
//! plain `files` unless the owner named it as reading. A write tool
//! (`Write`, `Edit`…) — which no sandbox holds — aimed outside the working
//! folder and the paths allowed is decided as `other` too.
//!
//! WHAT THE PLATFORM CAN'T HOLD IS UNENFORCED (`enforcement`): with the
//! sandbox off, unavailable here (Linux without bubblewrap and socat; any
//! other OS), or widened by the working folder's own Claude Code settings,
//! writes and the network are treated as not held — under `none`/
//! `allowlist` every command but a read command is judged `web` (Hearthloom can't tell
//! which programs stay off the network). The Agents page says so in plain
//! words (`view`).
//!
//! A RUN IS JUDGED BY WHAT IT WAS STARTED WITH (`launch`, `for_run`): the
//! bridge records the envelope and what held when it started the process,
//! and a call counts as held only where that run was held AND the envelope
//! as it is now would be, within no more than it allows now. An envelope
//! changed mid-run never makes a running process look more confined than
//! it is; a run with no record holds nothing.
//!
//! THE FETCH ENVELOPE (`PRESET_FETCH`): a task that brings outside text in
//! runs with the network as configured, NO secrets, no record key, and
//! writes only in a scratch folder of its own (its working folder): the
//! sandbox is always on for it, a fetch doesn't start where the sandbox
//! can't hold (`run_plan`), a command it runs while nothing holds is
//! refused, and a write tool aimed anywhere else is refused. Claude Code's
//! temp folder, which its sandbox leaves writable, is moved into the
//! scratch folder and the system's shared temp folders are denied
//! (`fetch_temp`). Of what Hearthloom holds it READS only its scratch
//! folder, which lies inside the data home beside the record and every
//! other run's MCP config (`fetch_reads` in its settings; `judge` refuses
//! any call naming a path outside it).
//!
//! A WRITABLE PATH never holds the data home, nor leads into it through a
//! link (`touches_data_home`) — checked when the envelope is saved or
//! arrives, and again when a run starts (`run_plan`: one that has come to
//! lead there is never handed to the sandbox) and by `judge`, since a link
//! can be made later (`without_paths_into`).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use hearthloom_core::store::{
    plain_command_words, read_command_match, AgentRow, AgentTaskRow, ENVELOPE_KEY, PRESET_FETCH,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::AppState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    /// No host at all.
    None,
    /// Only the hosts listed.
    Allowlist,
    /// Any host — what an agent without an envelope has always had.
    #[default]
    Open,
}

/// One agent's envelope. The default is what a Claude Code agent had
/// before envelopes existed: the network open, the sandbox off, no
/// further writable paths and no secrets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default)]
    pub network: Network,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub write_paths: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub sandbox: bool,
}

const MAX_HOSTS: usize = 50;
const MAX_WRITE_PATHS: usize = 20;
const MAX_SECRETS: usize = 20;

/// Where a run secret is sealed: `HEARTHLOOM_RUN_SECRET_<NAME>`.
const RUN_SECRET_PREFIX: &str = "HEARTHLOOM_RUN_SECRET_";

/// Names a run secret may not take: they steer the programs the run
/// starts (the loader, the shell, git, proxies), or Claude Code itself (an
/// Anthropic key would be billed instead of the owner's plan — the pool's
/// rule), or are what every run already inherits.
const RESERVED_PREFIXES: &[&str] = &[
    "HEARTHLOOM_",
    "CLAUDE",
    "ANTHROPIC_",
    "LD_",
    "DYLD_",
    "NODE_",
    "LC_",
    "BASH_",
    "GIT_",
    "SSH_",
];
const RESERVED_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TERM",
    "TZ",
    "LANG",
    "ENV",
    "IFS",
    "CDPATH",
    "PROMPT_COMMAND",
    "EDITOR",
    "VISUAL",
    "PAGER",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PERL5OPT",
    "PERL5LIB",
    "RUBYOPT",
    "JAVA_TOOL_OPTIONS",
];

/// A run secret's name, checked: upper-case letters, digits and `_`,
/// starting with a letter, never one that steers a program.
pub fn check_secret_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    let shaped = (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_uppercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !shaped {
        return Err(anyhow!(
            "{name:?}: a secret's name is upper-case letters, digits and _ (like DEPLOY_TOKEN)"
        ));
    }
    if RESERVED_NAMES.contains(&name) || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Err(anyhow!(
            "{name:?} would steer the programs the run starts — choose another name"
        ));
    }
    Ok(name.to_string())
}

/// The sealed variable a run secret lives in.
pub fn run_secret_var(name: &str) -> String {
    format!("{RUN_SECRET_PREFIX}{name}")
}

/// The run secrets this node holds (names only — never a value).
pub fn run_secret_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.into_string().ok()?;
            let name = k.strip_prefix(RUN_SECRET_PREFIX)?.to_string();
            (!v.is_empty()).then_some(name)
        })
        .filter(|n| check_secret_name(n).is_ok())
        .collect();
    names.sort();
    names
}

/// Seal a run secret (an empty value forgets it). The value never comes
/// back out of the daemon except into a run that names it — nor into an
/// error: a NUL, which no environment variable can hold (setting one would
/// panic, the value in its message), is refused here.
pub fn set_run_secret(state: &AppState, name: &str, value: &str) -> Result<()> {
    let name = check_secret_name(name)?;
    if value.contains(['\n', '\r', '\0']) || value.len() > 8192 {
        return Err(anyhow!(
            "a secret is one line of up to 8192 characters, with no NUL"
        ));
    }
    hearthloom_core::secrets::set_env_vars(
        state.home.root(),
        &[(&run_secret_var(&name), value.trim())],
    )
}

fn check_host(raw: &str) -> Result<String> {
    let host = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let bare = host.strip_prefix("*.").unwrap_or(&host);
    let shaped = !bare.is_empty()
        && host.len() <= 253
        && bare.contains('.')
        && bare
            .split('.')
            .all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-'))
        && bare
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    if !shaped {
        return Err(anyhow!(
            "{raw:?} isn't a host name (like api.example.com or *.example.com — no scheme, port or path)"
        ));
    }
    if bare.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err(anyhow!("{raw:?}: name hosts, not addresses"));
    }
    Ok(host)
}

/// Does `path` — as written, or where it lands on disk, links resolved
/// (`root_at`, walked in a child process: a writable path can be on a
/// mount that stopped answering) — hold the Hearthloom data folder or lie
/// inside it? One whose landing can't be told (a link to nowhere, a part
/// that can't be read, a walk that doesn't finish) counts as holding it
/// (fail closed).
fn touches_data_home(path: &Path, data_home: &Path) -> bool {
    let homes = [
        Some(data_home.to_path_buf()),
        data_home.canonicalize().ok(),
        root_at(data_home),
    ];
    let Some(real) = root_at(path) else {
        return true;
    };
    [path.to_path_buf(), real].iter().any(|p| {
        homes
            .iter()
            .flatten()
            .any(|home| p.starts_with(home) || home.starts_with(p))
    })
}

/// A writable path, checked: absolute (or `~/…`), no `.` or `..` parts,
/// never the whole disk or home folder, and never the Hearthloom data
/// folder nor one that holds it (the daemon is its sole writer) — as
/// written, or through a link to it.
fn check_write_path(raw: &str, data_home: &Path) -> Result<String> {
    let path = super::expand_home(raw);
    if !path.is_absolute() {
        return Err(anyhow!(
            "{raw:?}: give a full path (or one starting with ~/)"
        ));
    }
    if path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    }) {
        return Err(anyhow!("{raw:?}: no . or .. in a writable path"));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if path.parent().is_none() || home.as_deref() == Some(path.as_path()) {
        return Err(anyhow!("{raw:?} is too wide — name a folder inside it"));
    }
    if touches_data_home(&path, data_home) {
        return Err(anyhow!(
            "{raw:?} holds Hearthloom's own data, which only Hearthloom writes (or leads \
             somewhere Hearthloom can't tell)"
        ));
    }
    Ok(path.display().to_string())
}

impl Envelope {
    /// The envelope an agent runs under: its stored one, or the default
    /// when none is set. One that can't be read is the strictest there is
    /// (no network, no secrets, no further writes, the sandbox on). So is
    /// an unset one of an agent in a sandbox of its harness's own (Codex):
    /// its commands never had the network, and no update gives it to them.
    /// That sandbox is always on.
    pub fn of(agent: &AgentRow) -> Envelope {
        let own = super::own_sandbox(agent);
        match agent.config.get(ENVELOPE_KEY) {
            None | Some(Value::Null) if own => Envelope::strictest(),
            None | Some(Value::Null) => Envelope::default(),
            Some(raw) => serde_json::from_value::<Envelope>(raw.clone())
                .ok()
                .map(|mut e| {
                    e.secrets.retain(|s| check_secret_name(s).is_ok());
                    e.hosts.retain(|h| check_host(h).is_ok());
                    e.sandbox |= own;
                    e
                })
                .unwrap_or_else(Envelope::strictest),
        }
    }

    pub fn strictest() -> Envelope {
        Envelope {
            network: Network::None,
            sandbox: true,
            ..Default::default()
        }
    }

    /// The owner's input, checked strictly: an unknown key, mode, host,
    /// path or secret name is refused by name.
    pub fn check(raw: &Value, data_home: &Path) -> Result<Envelope> {
        let obj = raw
            .as_object()
            .ok_or_else(|| anyhow!("an envelope is an object"))?;
        if let Some(other) = obj.keys().find(|k| {
            !["network", "hosts", "write_paths", "secrets", "sandbox"].contains(&k.as_str())
        }) {
            return Err(anyhow!("an envelope has no {other:?}"));
        }
        // a value that isn't text is refused, never read as absent (open)
        let network = match raw.get("network") {
            None | Some(Value::Null) => Network::Open,
            Some(Value::String(mode)) => match mode.as_str() {
                "none" => Network::None,
                "allowlist" => Network::Allowlist,
                "open" => Network::Open,
                other => {
                    return Err(anyhow!(
                        "network must be none, allowlist or open (not {other:?})"
                    ))
                }
            },
            Some(_) => {
                return Err(anyhow!(
                    "network must be none, allowlist or open, written as text"
                ))
            }
        };
        let list = |key: &str, max: usize| -> Result<Vec<String>> {
            let items: Vec<String> = match raw.get(key) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) if items.len() <= max => items
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(String::from)
                            .ok_or_else(|| anyhow!("{key} must be a list of text"))
                    })
                    .collect::<Result<_>>()?,
                Some(Value::Array(_)) => return Err(anyhow!("at most {max} {key}")),
                Some(_) => return Err(anyhow!("{key} must be a list")),
            };
            Ok(items.into_iter().filter(|s| !s.trim().is_empty()).collect())
        };
        let mut hosts = list("hosts", MAX_HOSTS)?
            .iter()
            .map(|h| check_host(h))
            .collect::<Result<Vec<_>>>()?;
        hosts.sort();
        hosts.dedup();
        match network {
            Network::Allowlist if hosts.is_empty() => {
                return Err(anyhow!("an allowlist names at least one host"))
            }
            Network::None | Network::Open if !hosts.is_empty() => {
                return Err(anyhow!("hosts are only for network: allowlist"))
            }
            _ => {}
        }
        let mut write_paths = list("write_paths", MAX_WRITE_PATHS)?
            .iter()
            .map(|p| check_write_path(p, data_home))
            .collect::<Result<Vec<_>>>()?;
        write_paths.dedup();
        let mut secrets = list("secrets", MAX_SECRETS)?
            .iter()
            .map(|s| check_secret_name(s))
            .collect::<Result<Vec<_>>>()?;
        secrets.sort();
        secrets.dedup();
        let sandbox = match raw.get("sandbox") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(anyhow!("sandbox is true or false")),
        };
        Ok(Envelope {
            network,
            hosts,
            write_paths,
            secrets,
            sandbox,
        })
    }

    /// The envelope a task runs under: the agent's own, or for a fetch
    /// task the network as set and nothing else — no secrets, no further
    /// writable paths (it writes only in its scratch folder), and the
    /// sandbox on whatever the agent's own says: it is what holds the
    /// fetch's commands to that folder.
    pub fn for_task(&self, task: &AgentTaskRow) -> Envelope {
        if is_fetch(task) {
            Envelope {
                network: self.network,
                hosts: self.hosts.clone(),
                write_paths: Vec::new(),
                secrets: Vec::new(),
                sandbox: true,
            }
        } else {
            self.clone()
        }
    }

    /// The envelope without the writable paths that now lead into the data
    /// home (`touches_data_home`: a folder swapped for a link since it was
    /// checked): what a run is started with — the sandbox is never handed
    /// one — and what its calls are judged by.
    pub fn without_paths_into(mut self, data_home: &Path) -> Envelope {
        self.write_paths
            .retain(|p| !touches_data_home(&super::expand_home(p), data_home));
        self
    }
}

pub fn is_fetch(task: &AgentTaskRow) -> bool {
    task.preset.as_deref() == Some(PRESET_FETCH)
}

/// Whether Claude Code's sandbox can run on this machine, and why not.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Support {
    pub sandbox: bool,
    pub why: Option<String>,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
thread_local! {
    static SUPPORT_FOR_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tests on any platform: say whether the sandbox can run (None: ask the
/// machine). Per thread — a `#[tokio::test]` runs on one.
#[cfg(test)]
pub(crate) fn pretend_sandbox_for_test(can: Option<bool>) {
    SUPPORT_FOR_TEST.with(|s| s.set(can));
}

pub fn sandbox_support() -> Support {
    #[cfg(test)]
    if let Some(can) = SUPPORT_FOR_TEST.with(|s| s.get()) {
        return Support {
            sandbox: can,
            why: (!can).then(|| "this test machine has none".to_string()),
        };
    }
    if cfg!(target_os = "macos") {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            return Support {
                sandbox: true,
                why: None,
            };
        }
        return Support {
            sandbox: false,
            why: Some("macOS's sandbox-exec is missing on this Mac".into()),
        };
    }
    if cfg!(target_os = "linux") {
        let missing: Vec<&str> = ["bwrap", "socat"]
            .into_iter()
            .filter(|p| !on_path(p))
            .collect();
        if missing.is_empty() {
            return Support {
                sandbox: true,
                why: None,
            };
        }
        return Support {
            sandbox: false,
            why: Some(format!(
                "this Linux machine lacks {} (install bubblewrap and socat)",
                missing.join(" and ")
            )),
        };
    }
    Support {
        sandbox: false,
        why: Some("Claude Code's sandbox runs only on macOS and Linux".into()),
    }
}

/// What a working folder's own Claude Code settings (`.claude/
/// settings.json`, loaded by `--setting-sources project`) add that widens
/// the sandbox or skips Hearthloom, if anything (`folder_review`; the tests'
/// shorthand).
#[cfg(test)]
pub fn folder_widens(cwd: &Path) -> Option<String> {
    folder_review(cwd).widens
}

/// What a working folder's own settings hold, read once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FolderReview {
    /// What widens the sandbox or skips Hearthloom, in words; None when
    /// nothing does.
    pub widens: Option<String>,
    /// It names hooks, which every run turns off (`run_settings`).
    pub hooks: bool,
}

/// The note the Agents page shows for a folder whose settings name hooks.
pub const HOOKS_OFF_NOTE: &str = "The working folder's own Claude Code hooks are turned off in \
     its runs: they would run on this machine outside the sandbox, with the run's secrets.";

/// List settings combine across sources, so the run's own settings can't
/// take these back. The other commands Claude Code runs on its own
/// (`statusLine`, the credential helpers) run on the host, outside the
/// sandbox and the permission tool, with the run's secrets; `env` hands the
/// run variables no run secret may name; the sandbox's own network settings
/// open local sockets, ports, services or a proxy of the folder's choosing.
/// Each counts, set to anything but false or empty (fail closed). HOOKS
/// DON'T: every run's settings set `disableAllHooks`, which outranks the
/// folder's own setting (flag settings outrank project settings; checked
/// with Claude Code 2.1.330: neither `.claude/settings.json`'s hooks nor a
/// `disableAllHooks: false` there ran one) — so a folder with hooks holds
/// its runs, and the page says its hooks are off (`HOOKS_OFF_NOTE`).
pub fn folder_review(cwd: &Path) -> FolderReview {
    let unreadable = || FolderReview {
        widens: Some("its .claude/settings.json, which Hearthloom can't read".into()),
        hooks: false,
    };
    let text = match folder_settings(cwd) {
        Ok(Some(text)) => text,
        Ok(None) => return FolderReview::default(),
        Err(()) => return unreadable(),
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return unreadable();
    };
    let listed = |p: &str| {
        v.pointer(p)
            .and_then(|x| x.as_array())
            .is_some_and(|a| !a.is_empty())
    };
    let mut found: Vec<&str> = Vec::new();
    if listed("/sandbox/excludedCommands") {
        found.push("commands that run outside the sandbox");
    }
    if listed("/sandbox/filesystem/allowWrite") || listed("/permissions/additionalDirectories") {
        found.push("more writable folders");
    }
    if listed("/sandbox/network/allowedDomains") {
        found.push("more hosts");
    }
    if listed("/permissions/allow") {
        found.push("actions allowed without asking (those never reach Hearthloom)");
    }
    let set = |p: &str| match v.pointer(p) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(_) => true,
    };
    if [
        "/statusLine",
        "/apiKeyHelper",
        "/awsAuthRefresh",
        "/awsCredentialExport",
        "/gcpAuthRefresh",
        "/otelHeadersHelper",
        "/proxyAuthHelper",
    ]
    .into_iter()
    .any(set)
    {
        found.push("hooks or other commands Claude Code runs on its own, outside the sandbox");
    }
    if set("/env") {
        found.push("environment variables of its own");
    }
    if [
        "/sandbox/network/allowUnixSockets",
        "/sandbox/network/allowAllUnixSockets",
        "/sandbox/network/allowLocalBinding",
        "/sandbox/network/allowMachLookup",
        "/sandbox/network/httpProxyPort",
        "/sandbox/network/socksProxyPort",
        "/sandbox/enableWeakerNetworkIsolation",
    ]
    .into_iter()
    .any(set)
    {
        found.push("local sockets, ports, services or a proxy for commands to reach");
    }
    FolderReview {
        widens: (!found.is_empty())
            .then(|| format!("its .claude/settings.json adds {}", found.join(", "))),
        hooks: set("/hooks"),
    }
}

/// The most of a folder's settings file read (`folder_settings`).
const SETTINGS_BYTES: u64 = 1 << 20;

/// How long reading a folder's settings may take (`folder_settings`).
const SETTINGS_WAIT: std::time::Duration = crate::child_env::LOOK_WAIT;

/// The read `folder_settings` runs in its own process (`$1` the working
/// folder, `$2` the most bytes to print): `.claude` a real folder and its
/// settings a plain file, neither a link. Exit 4: there is none; any other
/// failure: it can't be read.
const READ_SETTINGS: &str = r#"[ -e "$1" ] || exit 4
cd -P -- "$1" 2>/dev/null || exit 3
[ -L .claude ] && exit 3
[ -e .claude ] || exit 4
[ -d .claude ] || exit 3
[ -L .claude/settings.json ] && exit 3
[ -e .claude/settings.json ] || exit 4
[ -f .claude/settings.json ] || exit 3
exec head -c "$2" .claude/settings.json"#;

#[cfg(test)]
thread_local! {
    static SETTINGS_READ_FOR_TEST: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
}

/// Tests: run this script for the read instead (None: the real one). Per
/// thread.
#[cfg(test)]
pub(crate) fn settings_read_for_test(script: Option<&'static str>) {
    SETTINGS_READ_FOR_TEST.with(|s| s.set(script));
}

fn settings_read() -> &'static str {
    #[cfg(test)]
    if let Some(script) = SETTINGS_READ_FOR_TEST.with(|s| s.get()) {
        return script;
    }
    READ_SETTINGS
}

/// A working folder's `.claude/settings.json`, read without waiting on
/// anything its writers control: IN A CHILD PROCESS, given `SETTINGS_WAIT`.
/// `.claude` can be a mount of its own (a stalled NFS export, a dead FUSE
/// daemon) while the working folder answers, and opening it or reading the
/// file then never returns — a thread of the daemon stuck so can't even
/// exit; a stuck child is left behind. `.claude` a real folder and the
/// settings a plain file, neither a link, at most `SETTINGS_BYTES`. A link,
/// a pipe (a read of it never ends), anything else, more than that, or a
/// read that doesn't finish in time is one Hearthloom can't read: Err.
/// Ok(None): there is none.
fn folder_settings(cwd: &Path) -> std::result::Result<Option<String>, ()> {
    // a folder whose read didn't finish is remembered for 30 seconds, so
    // repeated asks don't each leave another stuck child (`mount_alive`)
    static STALLED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, std::time::Instant>>,
    > = std::sync::OnceLock::new();
    let stalled = STALLED.get_or_init(Default::default);
    if stalled
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(cwd)
        .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30))
    {
        return Err(());
    }
    let read = read_folder_settings(cwd);
    if read == Err(Stalled::Yes) {
        stalled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(cwd.to_path_buf(), std::time::Instant::now());
    }
    read.map_err(|_| ())
}

/// Why a folder's settings couldn't be read: the read didn't finish in
/// time (`Yes`), or anything else (`No`).
#[derive(Debug, PartialEq)]
enum Stalled {
    Yes,
    No,
}

/// `folder_settings`' read, in its child process (`child_env::run_within`,
/// given `SETTINGS_WAIT`; the script prints at most `SETTINGS_BYTES` + 1).
fn read_folder_settings(cwd: &Path) -> std::result::Result<Option<String>, Stalled> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(settings_read())
        .arg("sh")
        .arg(cwd)
        .arg((SETTINGS_BYTES + 1).to_string())
        .env_clear()
        .envs(crate::child_env::inherited());
    let out = match crate::child_env::run_within(command, None, SETTINGS_WAIT) {
        Ok(out) => out,
        Err(crate::child_env::Unfinished::Stalled) => return Err(Stalled::Yes),
        Err(_) => return Err(Stalled::No),
    };
    if out.stdout.len() as u64 > SETTINGS_BYTES {
        return Err(Stalled::No);
    }
    match out.status.code() {
        Some(0) => String::from_utf8(out.stdout)
            .map(Some)
            .map_err(|_| Stalled::No),
        Some(4) => Ok(None),
        _ => Err(Stalled::No),
    }
}

/// What of an envelope actually holds on this machine, for this run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Enforcement {
    /// The sandbox will run (Claude Code's, or Codex's own).
    pub sandbox: bool,
    /// Commands can't write outside the working folder and the paths
    /// allowed (and Claude Code's own temp folder, which a fetch's run
    /// keeps inside its scratch folder — `fetch_temp`).
    pub writes: bool,
    /// Commands can't reach a host the envelope doesn't allow.
    pub network: bool,
    /// WebFetch and WebSearch are refused outright (network `none`).
    pub web_tools_denied: bool,
    /// Plain sentences about what doesn't hold, for the Agents page.
    pub notes: Vec<String>,
}

/// Pure: the envelope, the platform, and the folder's own settings.
pub fn enforcement_with(env: &Envelope, support: &Support, folder: Option<&str>) -> Enforcement {
    let sandbox = env.sandbox && support.sandbox;
    let held = sandbox && folder.is_none();
    let mut notes = Vec::new();
    let reach = if env.network == Network::Open {
        "write anywhere this account can"
    } else {
        "write anywhere this account can and reach any host"
    };
    if !env.sandbox {
        notes.push(format!(
            "The sandbox is off: nothing stops a command from crossing the envelope, so every \
             command is judged as if it could {reach}."
        ));
    } else if !support.sandbox {
        notes.push(format!(
            "The sandbox can't run here — {} — so it is treated as off: every command is judged \
             as if it could {reach}.",
            support.why.as_deref().unwrap_or("this platform has none")
        ));
    } else if let Some(folder) = folder {
        notes.push(format!(
            "The working folder's own Claude Code settings widen the sandbox ({folder}), so it \
             is treated as not holding."
        ));
    }
    if !held && env.network != Network::Open {
        notes.push(
            "Every command but one of its read commands, written whole, is judged as web: \
             nothing holds it to the hosts allowed, and Hearthloom can't tell which programs \
             stay off the network."
                .into(),
        );
    }
    match env.network {
        Network::None => notes.push("WebFetch and WebSearch are refused outright.".into()),
        Network::Allowlist => notes.push(
            "WebFetch reaches only the hosts allowed, and WebSearch is refused outright.".into(),
        ),
        Network::Open => {}
    }
    Enforcement {
        sandbox,
        writes: held,
        network: held && env.network != Network::Open,
        web_tools_denied: env.network == Network::None,
        notes,
    }
}

pub fn enforcement(env: &Envelope, cwd: Option<&Path>) -> Enforcement {
    let folder = cwd.map(folder_review).unwrap_or_default();
    let mut enf = enforcement_with(env, &sandbox_support(), folder.widens.as_deref());
    if folder.hooks {
        enf.notes.push(HOOKS_OFF_NOTE.into());
    }
    enf
}

/// What holds of an envelope kept by Codex's own sandbox (codex_profile.rs):
/// always on, whatever the folder holds — a run Hearthloom can't hold that
/// way doesn't start.
pub fn profile_enforcement(env: &Envelope) -> Enforcement {
    let mut notes = vec![
        "Codex's own sandbox is always on. Commands read only the working folder, the writable \
         paths, the system's and Homebrew's programs and your git settings — so tools kept in \
         your home folder (a Rust or Node version manager's, for example) don't run."
            .to_string(),
        "An approved change of files isn't held by that sandbox: Hearthloom checks where each \
         file it names really is, before it asks you and again after you answer."
            .to_string(),
        "Commands can't use a git repository deeper in the working folder, nor read a .claude, \
         .codex, .agents or .gemini folder there. Git run there acts on the repository around it. \
         To work in such a repository, make it the working folder. Testing the agent says where \
         git won't work."
            .to_string(),
        "It has no web search and no page reader: it reaches hosts only with commands.".to_string(),
    ];
    if env.network != Network::None {
        notes.push(
            "Commands reach hosts through Codex's own proxy. A program that doesn't use one (ssh, \
             for example) can't connect, and this machine and your local network stay out of \
             reach."
                .into(),
        );
    }
    Enforcement {
        sandbox: true,
        writes: true,
        network: env.network != Network::Open,
        web_tools_denied: true,
        notes,
    }
}

/// What holds of an envelope kept by Antigravity's own sandbox
/// (agy_profile.rs): always on, for its commands.
pub fn agy_enforcement(env: &Envelope) -> Enforcement {
    let mut notes = vec![
        "Antigravity's own sandbox is always on for its commands. They read and write the working \
         folder and the writable paths, and read the system's programs and your git settings — so \
         tools kept in your home folder don't run."
            .to_string(),
        "Its own file tools aren't held by that sandbox: Hearthloom checks where each file really \
         is before it asks you, again after you answer, and once more when it is written. A file \
         that turns out to lead elsewhere ends the run, but by then it is written."
            .to_string(),
        "Antigravity goes on by itself if the check before an action fails, so nothing rests on it \
         alone: Hearthloom answers no to any action that check didn't just pass."
            .to_string(),
        "Every command it runs can read this agent's secrets, and so can Antigravity itself: it \
         can't be given them for commands alone."
            .to_string(),
        "Commands can't change a repository's hooks or settings, nor a .claude, .codex, .agents or \
         .gemini folder, nor read a .env. That covers what is in the folder when a run starts, not \
         a repository the run itself makes or moves in."
            .to_string(),
        "It has no web search and no page reader: it reaches hosts only with commands.".to_string(),
        "Antigravity writes a small file for each command under ~/.gemini/sandbox and removes it. \
         Hearthloom can't move that elsewhere."
            .to_string(),
    ];
    match env.network {
        Network::None => {}
        Network::Allowlist => notes.push(
            "A host you allow also opens every host under it (example.com opens api.example.com, \
             and *.example.com opens example.com). That is wider than the list, so with hosts \
             allowed each command is decided as web too."
                .into(),
        ),
        Network::Open => notes.push(
            "An open network means every public web address. A public name that leads into your \
             local network may be reachable too; this machine isn't."
                .into(),
        ),
    }
    Enforcement {
        sandbox: true,
        writes: true,
        // a host opens the ones under it: not held to the list
        network: env.network == Network::None,
        web_tools_denied: true,
        notes,
    }
}

/// `enforcement`, by what holds this agent's envelope.
pub fn enforcement_for(agent: &AgentRow, env: &Envelope, cwd: Option<&Path>) -> Enforcement {
    match super::harness_of(agent).and_then(|h| h.own_sandbox) {
        Some(own) => (own.enforcement)(env),
        None => enforcement(env, cwd),
    }
}

/// What a running task's process was started with: the envelope its
/// settings file carried, what held then, and its folders.
#[derive(Debug, Clone, PartialEq)]
pub struct Launched {
    pub envelope: Envelope,
    pub enforcement: Enforcement,
    pub cwd: PathBuf,
    /// WHERE ITS FOLDERS LED WHEN IT STARTED: the working folder, then each
    /// write path, as written and as it landed (None: that couldn't be told,
    /// so it allows nothing). The files a call names are held to these
    /// (`held_at`), never to where a link leads by then: a run that can
    /// change a link on the way to one of its own folders could bring any
    /// other folder inside its bounds.
    led: Vec<(PathBuf, Option<PathBuf>)>,
    pub own: OwnFiles,
}

impl Launched {
    /// A run about to start in `cwd`. Blocking: each folder is walked in a
    /// child process.
    pub fn new(cwd: PathBuf, envelope: Envelope, enforcement: Enforcement) -> Launched {
        let led = own_roots(&cwd, &envelope)
            .map(|folder| {
                let at = root_at(&folder);
                (folder, at)
            })
            .collect();
        Launched {
            envelope,
            enforcement,
            cwd,
            led,
            own: OwnFiles::default(),
        }
    }

    /// The same for a run whose sandbox was planned first: its folders are
    /// where the plan, and so the sandbox, has them (`writes`: each of the
    /// envelope's write paths, in its order).
    pub fn planned(
        cwd: PathBuf,
        (folder, writes): (&Path, &[PathBuf]),
        envelope: Envelope,
        enforcement: Enforcement,
        own: OwnFiles,
    ) -> Launched {
        let at = std::iter::once(folder)
            .chain(writes.iter().map(PathBuf::as_path))
            .map(|at| Some(at.to_path_buf()))
            .chain(std::iter::repeat(None));
        let led = own_roots(&cwd, &envelope).zip(at).collect();
        Launched {
            envelope,
            enforcement,
            cwd,
            led,
            own,
        }
    }
}

/// The folders a run may write, as written.
fn own_roots<'a>(cwd: &Path, env: &'a Envelope) -> impl Iterator<Item = PathBuf> + 'a {
    std::iter::once(cwd.to_path_buf()).chain(env.write_paths.iter().map(|p| super::expand_home(p)))
}

/// Where a folder a run may write is, for what it names to be held to: where
/// it led when the run started, or where it leads now when it was given the
/// run since (or nothing is known of the run). Blocks.
fn held_at(run: Option<&Launched>, folder: &Path) -> Option<PathBuf> {
    match run.and_then(|r| r.led.iter().find(|(named, _)| named == folder)) {
        Some((_, then)) => then.clone(),
        None => root_at(folder),
    }
}

/// What a run has of its own, beside its working folder and its envelope's
/// write paths (Codex's, codex_app.rs; Antigravity's, agy_app.rs; nothing,
/// for the others).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnFiles {
    /// Folders no change of files may touch: what the run is held by.
    pub never: Vec<PathBuf>,
    /// Its temp folder, links resolved: it reads and writes there, in one of
    /// `never` too.
    pub temp: Option<PathBuf>,
    /// What git or a coding agent trusts where its name doesn't say so: git's
    /// settings in the home folder, and what a link of such a name leads to.
    /// No change of files may touch it.
    pub trusted: Vec<PathBuf>,
    /// Some: NO SANDBOX HOLDS ITS FILE READER, so each file it asks for is
    /// judged (`judge_read`), and these stay shut wherever they are.
    pub unread: Option<Vec<PathBuf>>,
}

fn launched_runs() -> &'static std::sync::Mutex<std::collections::HashMap<String, Launched>> {
    static RUNS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Launched>>,
    > = std::sync::OnceLock::new();
    RUNS.get_or_init(Default::default)
}

/// Forgets a run's record when the run ends, however it ends.
pub struct LaunchRecord(String);

impl Drop for LaunchRecord {
    fn drop(&mut self) {
        launched_runs()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

/// Record how a task's process is started (the bridge, right before it
/// starts it). Kept in memory only: a run outlives no restart of the daemon
/// (its governance token doesn't either).
pub fn launch(task_id: &str, launched: Launched) -> LaunchRecord {
    launched_runs()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(task_id.to_string(), launched);
    LaunchRecord(task_id.to_string())
}

pub fn launched(task_id: &str) -> Option<Launched> {
    launched_runs()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(task_id)
        .cloned()
}

/// Every host `then` lets a command reach is one `now` allows.
fn hosts_within(then: &Envelope, now: &Envelope) -> bool {
    match (then.network, now.network) {
        (Network::None, _) | (_, Network::Open) => true,
        (Network::Allowlist, Network::Allowlist) => {
            then.hosts.iter().all(|h| now.hosts.contains(h))
        }
        _ => false,
    }
}

/// What holds for a RUNNING task's commands, judged against the envelope
/// as it is now (`now`, `now_enf`, `now_cwd`): held only where the process
/// was started held, the envelope now would be held too, and what the
/// process may write or reach is within what the envelope now allows. No
/// record of how it was started: nothing holds.
pub fn for_run(
    launched: Option<&Launched>,
    now: &Envelope,
    now_enf: &Enforcement,
    now_cwd: Option<&Path>,
) -> Enforcement {
    let mut notes = now_enf.notes.clone();
    let Some(l) = launched else {
        notes
            .push("Hearthloom has no record of how this run was started, so nothing holds.".into());
        return Enforcement {
            sandbox: false,
            writes: false,
            network: false,
            web_tools_denied: false,
            notes,
        };
    };
    // `writes` is what held when it started: the sandbox, unwidened
    let held_then = l.enforcement.writes;
    let same_writes = now_cwd == Some(l.cwd.as_path())
        && l.envelope
            .write_paths
            .iter()
            .all(|p| now.write_paths.contains(p));
    let writes = held_then && now_enf.writes && same_writes;
    let network = held_then && now_enf.network && hosts_within(&l.envelope, now);
    if (now_enf.writes && !writes) || (now_enf.network && !network) {
        notes.push(
            "This run started under an envelope that holds less than the one set now; it is \
             judged by what its process has."
                .into(),
        );
    }
    Enforcement {
        sandbox: l.enforcement.sandbox && now_enf.sandbox,
        writes,
        network,
        web_tools_denied: l.enforcement.web_tools_denied,
        notes,
    }
}

/// A task's scratch folder (a fetch's, or a procedure run's — its approved
/// commit's files): under the data home's `agents/` folder, which is
/// written fresh for every run and never exported.
pub fn scratch_dir(state: &AppState, task_id: &str) -> PathBuf {
    run_folders(state).join(task_id)
}

/// Where every task's scratch folder is (`scratch_dir`). Each is its own
/// run's alone: no other run writes in one (`judge`, `run_settings`, a
/// procedure's sandbox).
pub fn run_folders(state: &AppState) -> PathBuf {
    state.home.root().join("agents").join("scratch")
}

/// The folder a task runs in: its scratch folder for a fetch task, else
/// its agent's working folder.
pub fn run_cwd(state: &AppState, agent: &AgentRow, task: &AgentTaskRow) -> Option<PathBuf> {
    if is_fetch(task) {
        Some(scratch_dir(state, &task.id))
    } else {
        super::workdir(&agent.config)
    }
}

/// THE PER-RUN SETTINGS FILE (`--settings`): the envelope in Claude Code's
/// own terms. A flag settings file outranks the folder's own for single
/// values; lists combine (`folder_review` says when the folder adds to
/// them). Nothing here ever ALLOWS an action — an allow rule would skip the
/// permission tool, and so Hearthloom.
pub fn run_settings(env: &Envelope, cwd: &Path, enf: &Enforcement) -> Value {
    let own_settings = [
        cwd.join(".claude").join("settings.json"),
        cwd.join(".claude").join("settings.local.json"),
    ];
    let mut deny: Vec<String> = vec![
        // the run can't widen the next run's envelope through its folder
        "Edit(/.claude/settings.json)".into(),
        "Edit(/.claude/settings.local.json)".into(),
    ];
    // the same by absolute path (`//…`), where the path reads as one rule
    for path in &own_settings {
        let path = path.display().to_string();
        if !path.contains(['(', ')']) {
            deny.push(format!("Edit(/{path})"));
        }
    }
    if env.network == Network::None {
        deny.extend(["WebFetch".into(), "WebSearch".into()]);
    }
    let domains: Vec<String> = match env.network {
        Network::None => Vec::new(),
        Network::Allowlist => env.hosts.clone(),
        Network::Open => vec!["*".into()],
    };
    let write_paths: Vec<String> = env
        .write_paths
        .iter()
        .map(|p| super::expand_home(p).display().to_string())
        .collect();
    json!({
        // no hook runs, the folder's own included: a hook runs on the host,
        // outside the sandbox and the permission tool, with the run's
        // secrets (this flag file outranks the folder's settings, its
        // `disableAllHooks: false` too — `folder_review`)
        "disableAllHooks": true,
        "permissions": {"deny": deny},
        "sandbox": {
            "enabled": enf.sandbox,
            // asked for and possible here: a run that can't sandbox stops
            // rather than run with decisions that counted on it
            "failIfUnavailable": enf.sandbox,
            // a sandboxed command still asks Hearthloom (the default was
            // true before Claude Code 2.1.324)
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "filesystem": {
                "allowWrite": write_paths,
                "denyWrite": own_settings.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            },
            "network": {
                "allowedDomains": domains,
                "strictAllowlist": env.network != Network::Open,
            },
        },
    })
}

/// No other run's own folder (`run_folders`) is a run's to write: its
/// sandbox denies them as well, should its working folder hold the data
/// home (a fetch, whose folder is one of them, writes only in its own).
/// Given as written and resolved, as `fetch_reads` gives its paths (the
/// sandbox matches real paths, and the data home can lie under a link;
/// `root_at`, walked in a child process).
pub fn deny_run_folders(settings: &mut Value, runs: &Path) {
    let spelled = runs.display().to_string();
    let real = root_at(runs)
        .map(|r| r.display().to_string())
        .filter(|r| *r != spelled);
    if let Some(deny) = settings
        .pointer_mut("/sandbox/filesystem/denyWrite")
        .and_then(|d| d.as_array_mut())
    {
        deny.push(Value::from(spelled));
        deny.extend(real.map(Value::from));
    }
}

/// A FETCH'S TEMP FOLDER IS ITS SCRATCH FOLDER. Beside the working folder,
/// Claude Code's sandbox leaves its per-user temp folder writable
/// (`<CLAUDE_CODE_TMPDIR>/claude-<uid>/`; by default under `/tmp` on macOS
/// and the system's temp folder on Linux) and hands it to sandboxed
/// commands as `$TMPDIR` — one folder shared by every run and session of
/// the account. A fetch writes only in its scratch folder, so its run gets
/// `CLAUDE_CODE_TMPDIR` and `TMPDIR` set to that folder (the returned
/// variables), and its settings deny writes to the system's shared temp
/// folders: should Claude Code still put its temp folder under one (it
/// falls back there when the override is a long path), a write to it is
/// refused, not shared. A data home inside a system temp folder leaves a
/// fetch nothing it may write (fail closed).
pub fn fetch_temp(settings: &mut Value, scratch: &Path) -> Vec<(String, String)> {
    let mut shared: Vec<String> = Vec::new();
    let tmpdir = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|t| t.is_absolute());
    let candidates = [PathBuf::from("/tmp"), PathBuf::from("/private/tmp")]
        .into_iter()
        .chain(
            tmpdir
                .iter()
                .flat_map(|t| [t.canonicalize().ok(), Some(t.clone())])
                .flatten(),
        );
    for dir in candidates {
        // only folders this machine has (a sandbox may refuse to bind one
        // that doesn't exist); written without a trailing `/`
        let dir: PathBuf = dir.components().collect();
        let dir = dir.display().to_string();
        if Path::new(&dir).exists() && !shared.contains(&dir) {
            shared.push(dir);
        }
    }
    if let Some(deny) = settings
        .pointer_mut("/sandbox/filesystem/denyWrite")
        .and_then(|d| d.as_array_mut())
    {
        deny.extend(shared.into_iter().map(Value::from));
    }
    let scratch = scratch.display().to_string();
    vec![
        ("CLAUDE_CODE_TMPDIR".to_string(), scratch.clone()),
        ("TMPDIR".to_string(), scratch),
    ]
}

/// A FETCH READS ONLY ITS SCRATCH FOLDER of what Hearthloom holds, and
/// none of the account's own files. Its scratch folder lies inside the data
/// home, beside the record, every other run's MCP config (which carries
/// that agent's record key) and every other fetch's scratch folder. The
/// run's settings turn on Claude Code's read block
/// (`blockReadsOutsideWorkingDirectories`): its file tools refuse reads
/// outside the working folder (the scratch folder), and its sandboxed
/// commands lose the home folder and the other roots that hold the
/// account's files (`/Users`, `/home`, `/Volumes`…) save the working
/// folder, the session's temp folder (also the scratch folder —
/// `fetch_temp`) and what Claude Code re-opens for git (never
/// `~/.git-credentials`); a fetch never starts where the block doesn't
/// reach its commands (`run_plan`). Its sandbox also denies sandboxed
/// commands the data home wherever it lies (`denyRead`) save the scratch
/// folder itself (`allowRead`). Each path is given as written and resolved
/// (the sandbox matches real paths; `root_at`, walked in a child process).
/// `judge` holds the same line for every call that names a path.
pub fn fetch_reads(settings: &mut Value, data_home: &Path, scratch: &Path) {
    let forms = |p: &Path| -> Vec<Value> {
        let mut out: Vec<String> = vec![p.display().to_string()];
        if let Some(real) = root_at(p) {
            let real = real.display().to_string();
            if !out.contains(&real) {
                out.push(real);
            }
        }
        out.into_iter().map(Value::from).collect()
    };
    settings["permissions"]["blockReadsOutsideWorkingDirectories"] = json!(true);
    settings["sandbox"]["filesystem"]["denyRead"] = Value::Array(forms(data_home));
    settings["sandbox"]["filesystem"]["allowRead"] = Value::Array(forms(scratch));
}

/// EVERY PATH A TOOL CALL NAMES: its `path` and every `…_path` field
/// (`file_path`, `notebook_path`…), whichever of them the tool acts on — a
/// call can carry an in-bounds decoy beside the path it writes. None for
/// one that isn't text (where it lands can't be told). `~` is the home
/// folder, as it is to the tool that gets the path: taken as a name, it
/// would be a folder inside the working one.
fn named_paths(input: &Value) -> Vec<Option<String>> {
    input
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, v)| (*key == "path" || key.ends_with("_path")) && !v.is_null())
        .map(|(_, v)| {
            let p = v.as_str()?;
            if !p.trim_start().starts_with('~') {
                return Some(p.to_string());
            }
            // one that can't be expanded (no HOME here, another user's)
            // may still be by the tool
            let home = super::expand_home(p);
            home.is_absolute()
                .then(|| home.to_str().map(str::to_string))?
        })
        .collect()
}

/// The most paths one call to a write tool may name (its own take one).
const PATHS_NAMED: usize = 20;

/// Why a fetch task's tool call reaches outside its scratch folder, or
/// None. Every path a call names (`named_paths`: `file_path`,
/// `notebook_path`, `path`…, relative to the run's folder) must lie inside
/// the scratch folder, links resolved; a file pattern (`Glob`'s `pattern`,
/// `Grep`'s `glob`) must be relative with no `..` part, and hold no brace
/// (`{..,x}/*` expands to `../*`) and no backslash (an escape): what it
/// names is then only what it says. Fails closed: a path whose landing
/// can't be told is outside.
fn fetch_reaches_out(tool: &str, input: &Value, base: &Path, scratch: &Path) -> Option<String> {
    let outside = "a fetch task reads and writes only in its own scratch folder";
    for path in named_paths(input) {
        match path {
            Some(p) if inside(&p, base, scratch) => {}
            _ => return Some(outside.to_string()),
        }
    }
    let patterns = [
        (tool == "Glob").then(|| input.get("pattern")).flatten(),
        input.get("glob"),
    ];
    for pattern in patterns.into_iter().flatten() {
        let Some(p) = pattern.as_str() else {
            return Some(outside.to_string());
        };
        if p.starts_with('/')
            || p.starts_with('~')
            || p.contains(['{', '}', '\\'])
            || p.split('/').any(|part| part == "..")
        {
            return Some(outside.to_string());
        }
    }
    None
}

/// The run secrets the envelope names, as the run gets them (`NAME`,
/// value). A name with nothing sealed under it is left out.
pub fn run_env(env: &Envelope) -> Vec<(String, String)> {
    env.secrets
        .iter()
        .filter(|n| check_secret_name(n).is_ok())
        .filter_map(|name| {
            std::env::var(run_secret_var(name))
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| (name.clone(), v))
        })
        .collect()
}

/// How one tool call is judged against the envelope.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Judgement {
    /// The classes it is decided under (strictest wins); the first is the
    /// one an approval records.
    pub classes: Vec<&'static str>,
    /// Why, in a few words (an approval's detail).
    pub why: Option<String>,
    /// Refused before any policy: the envelope forbids it outright.
    pub refuse: Option<String>,
    /// A change of files: where each file it names lands, links resolved,
    /// in the order named (`judge_edit`, a write tool's in `judge`). What a
    /// yes is given for.
    pub lands: Vec<PathBuf>,
}

impl Judgement {
    fn one(class: &'static str) -> Judgement {
        Judgement {
            classes: vec![class],
            ..Judgement::default()
        }
    }
}

/// A `Bash` call against an envelope. Fails closed: a command that isn't
/// plain words is never `read`, and could reach the network. While nothing
/// holds the network to the envelope's hosts, any command could reach one
/// — `reaches_network` only spots well-known ones (a script, `./upload`,
/// `git push` aren't on it) — so only a read command the owner wrote whole,
/// and that list doesn't flag, counts as staying off it.
pub fn judge_bash(
    input: &Value,
    env: &Envelope,
    enf: &Enforcement,
    read_commands: &[String],
) -> Judgement {
    let Some(command) = input["command"].as_str() else {
        return Judgement {
            classes: vec!["other", "files"],
            why: Some("a command Hearthloom couldn't read".into()),
            refuse: None,
            lands: Vec::new(),
        };
    };
    let leaves = input["dangerouslyDisableSandbox"] == json!(true);
    let (writes_held, net_held) = if leaves {
        (false, false)
    } else {
        (enf.writes, enf.network)
    };
    let words = plain_command_words(command);
    let read_entry = words
        .as_ref()
        .and_then(|w| read_command_match(w, read_commands));
    let net_crosses = env.network != Network::Open
        && !net_held
        && (read_entry.is_none() || super::reaches_network(command));
    if let Some(entry) = read_entry {
        if !net_crosses && !leaves {
            return Judgement {
                classes: vec!["read"],
                why: Some(format!(
                    "one of its read commands (`{entry}`), the whole command as you wrote it"
                )),
                refuse: None,
                lands: Vec::new(),
            };
        }
    }
    let mut classes = Vec::new();
    let mut why = Vec::new();
    if leaves {
        classes.push("other");
        why.push("it asks to run outside the sandbox".to_string());
    }
    if net_crosses {
        classes.push("web");
        why.push(if words.is_none() {
            "it isn't plain words, so it could reach a host the envelope doesn't allow".to_string()
        } else if super::reaches_network(command) {
            "it could reach a host the envelope doesn't allow".to_string()
        } else {
            "nothing holds it to the hosts allowed, so it could reach one the envelope doesn't"
                .to_string()
        });
    }
    classes.push("files");
    why.push(if writes_held {
        "it may write, inside the paths allowed".to_string()
    } else {
        "it may write, and nothing holds it to the paths allowed".to_string()
    });
    Judgement {
        classes,
        why: Some(why.join("; ")),
        refuse: None,
        lands: Vec::new(),
    }
}

/// Is `path` (as a tool names it, relative to `cwd`) inside `root`? A
/// path through a link that leads out is not. A path — or a root — whose
/// folders don't exist yet (a write tool makes them) is judged by its
/// nearest folder that does, resolved, plus the names still to be made.
/// Both walked in a child process (`written_at`, `root_at`); never a path
/// with a `.` or `..` part, nor one whose landing can't be told.
fn inside(path: &str, cwd: &Path, root: &Path) -> bool {
    lands_inside(
        written_at(path, Some(cwd)).as_deref(),
        path,
        root_at(root).as_deref(),
    )
}

/// Does a run's folder have a glob character (`*`, `?`, `[`) in its path —
/// as written, or where it lands on disk, links resolved, folders still to
/// be made laid on the nearest that exists (`root_at`, walked in a child
/// process)? The process runs in the folder it lands in. One whose landing
/// can't be told counts as having one (fail closed).
pub fn glob_in_path(cwd: &Path) -> bool {
    let glob = |p: &Path| p.to_string_lossy().contains(['*', '?', '[']);
    glob(cwd) || root_at(cwd).is_none_or(|real| glob(&real))
}

/// Does a path have a `.` or `..` part?
fn dotted(p: &Path) -> bool {
    p.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    })
}

/// Is a write a tool names `path`, landing at `real` (`written_at`), inside
/// the root landing at `root` (`root_at`)? Never for a path with a `.` or
/// `..` part, nor where either landing can't be told.
fn lands_inside(real: Option<&Path>, path: &str, root: Option<&Path>) -> bool {
    match (real, root) {
        (Some(real), Some(root)) if !dotted(Path::new(path)) => real.starts_with(root),
        _ => false,
    }
}

/// Does a write landing at `real` (`written_at`) land clear of every run
/// folder under the one landing at `runs` (`root_at(run_folders)`) but the
/// one landing at `own`? False when a landing can't be told (None).
fn clear_of_other_runs(real: Option<&Path>, runs: Option<&Path>, own: Option<&Path>) -> bool {
    let (Some(real), Some(runs)) = (real, runs) else {
        return false;
    };
    !real.starts_with(runs) || own.is_some_and(|own| real.starts_with(own))
}

/// How long the walk of a write tool's path may take (`written_at`).
const WALK_WAIT: std::time::Duration = crate::child_env::LOOK_WAIT;

/// The walk `written_at` runs in its own process (`$1` an absolute path),
/// part by part as the system walks it: a part that exists is resolved
/// (links followed), `..` goes to the parent of where the walk is, a part
/// that doesn't exist yet is a name to be made. Prints where it lands;
/// exits 3 when that can't be told — a link to nowhere, a folder it can't
/// pass, a name under something that isn't a folder. A folder that exists
/// is named as the disk names it (`realpath`): on a disk that ignores case
/// `agents/SCRATCH` IS `agents/scratch`, and the walk must say so, as it
/// says it for the roots compared with (`root_at`) — `cd -P` and `pwd -P`
/// keep the spelling they were given. No `realpath` to run: can't be told.
const WALK_PATH: &str = r#"unset CDPATH
set -f
real() { r=$(realpath -- "$1" 2>/dev/null && echo x) || exit 3; r=${r%??}; }
at=/
IFS=/
for part in $1; do
  case $part in
    ''|.) ;;
    ..) at=${at%/*}; [ -n "$at" ] || at=/ ;;
    *)
      if [ -e "$at" ] && { [ ! -d "$at" ] || [ ! -x "$at" ]; }; then exit 3; fi
      if [ "$at" = / ]; then next=/$part; else next=$at/$part; fi
      if [ -d "$next" ]; then
        real "$next"; at=$r
      elif [ -e "$next" ]; then
        hops=0
        while [ -L "$next" ]; do
          hops=$((hops + 1)); [ "$hops" -le 40 ] || exit 3
          t=$(readlink -- "$next" && echo x) || exit 3; t=${t%??}
          case $t in /*) next=$t ;; *) next=${next%/*}/$t ;; esac
        done
        dir=${next%/*}; [ -n "$dir" ] || dir=/
        real "$dir"
        if [ "$r" = / ]; then at=/${next##*/}; else at=$r/${next##*/}; fi
      elif [ -L "$next" ]; then
        exit 3
      else
        at=$next
      fi ;;
  esac
done
printf '%s' "$at""#;

#[cfg(test)]
thread_local! {
    static WALK_FOR_TEST: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
}

/// Tests: what this thread pretends, to be taken up by the one a judgement
/// is made on (`judge_apart`).
#[cfg(test)]
pub(crate) fn pretended() -> impl FnOnce() + Send {
    let (walk, support, settings) = (
        WALK_FOR_TEST.with(|s| s.get()),
        SUPPORT_FOR_TEST.with(|s| s.get()),
        SETTINGS_READ_FOR_TEST.with(|s| s.get()),
    );
    move || {
        walk_for_test(walk);
        pretend_sandbox_for_test(support);
        settings_read_for_test(settings);
    }
}

/// Tests: run this script for the walk instead (None: the real one). Per
/// thread.
#[cfg(test)]
pub(crate) fn walk_for_test(script: Option<&'static str>) {
    WALK_FOR_TEST.with(|s| s.set(script));
}

/// Tests: the walk of this path alone never finishes, as on a mount that
/// stopped answering.
#[cfg(test)]
pub(crate) fn walk_stalls_for_test(path: &Path) {
    let stalls = format!("[ \"$1\" = '{}' ] && exec sleep 60\n", path.display());
    walk_for_test(Some(Box::leak((stalls + WALK_PATH).into_boxed_str())));
}

fn walk_script() -> &'static str {
    #[cfg(test)]
    if let Some(script) = WALK_FOR_TEST.with(|s| s.get()) {
        return script;
    }
    WALK_PATH
}

/// WHERE A WRITE TOOL'S PATH LANDS (`path` as it names it, relative to
/// `cwd`), walked IN A CHILD PROCESS given `WALK_WAIT` (`WALK_PATH`): the
/// path is the tool's choice and may pass through a mount that stopped
/// answering (`dead/../x` goes through `dead` first), where a thread of
/// the daemon would never return — nor could the daemon exit. None when
/// that can't be told: a relative path with no folder, a link to nowhere,
/// a part that can't be read, a walk that doesn't finish in time (that
/// path then remembered for 30 seconds, so asking again leaves no more
/// stuck children).
fn written_at(path: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let p = Path::new(path);
    let full = match (p.is_absolute(), cwd) {
        (true, _) => p.to_path_buf(),
        (false, Some(cwd)) => cwd.join(p),
        (false, None) => return None,
    };
    walk(full)
}

/// WHERE A ROOT LANDS — the working folder, a write path the envelope
/// allows, the run folders — walked as a write's path is (`walk`), never on
/// a thread of the daemon: a working folder or a write path can be on a
/// mount that stopped answering. A root not made yet is judged by its
/// nearest folder that exists, plus the names still to be made. None for a
/// root that isn't absolute or has a `.` or `..` part, or whose landing
/// can't be told (a link to nowhere, a walk that doesn't finish).
pub(super) fn root_at(root: &Path) -> Option<PathBuf> {
    if !root.is_absolute() || dotted(root) {
        return None;
    }
    walk(root.to_path_buf())
}

/// How a walk ended.
pub(super) enum Walked {
    At(PathBuf),
    /// Where it lands can't be told, as of a link to nowhere.
    Untold,
    /// It didn't finish, now or in the last 30 seconds: the disk isn't
    /// answering.
    Stalled,
}

pub(super) fn walk(full: PathBuf) -> Option<PathBuf> {
    match walked(full) {
        Walked::At(at) => Some(at),
        Walked::Untold | Walked::Stalled => None,
    }
}

/// The walk of an absolute path (`WALK_PATH`) in a child process given
/// `WALK_WAIT`; a path whose walk didn't finish is remembered for 30
/// seconds and not walked again meanwhile.
pub(super) fn walked(full: PathBuf) -> Walked {
    static STALLED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, std::time::Instant>>,
    > = std::sync::OnceLock::new();
    if !full.is_absolute() {
        return Walked::Untold;
    }
    let stalled = STALLED.get_or_init(Default::default);
    if stalled
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&full)
        .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30))
    {
        return Walked::Stalled;
    }
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(walk_script())
        .arg("sh")
        .arg(&full)
        .env_clear()
        .envs(crate::child_env::inherited());
    match crate::child_env::run_within(command, None, WALK_WAIT) {
        Ok(out) if out.status.success() && !out.stdout.is_empty() => {
            use std::os::unix::ffi::OsStringExt;
            let landed = PathBuf::from(std::ffi::OsString::from_vec(out.stdout));
            match landed.is_absolute() {
                true => Walked::At(landed),
                false => Walked::Untold,
            }
        }
        Err(crate::child_env::Unfinished::Stalled) => {
            stalled
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(full, std::time::Instant::now());
            Walked::Stalled
        }
        _ => Walked::Untold,
    }
}

const WRITE_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// The settings of its own a working folder gives Claude Code (`.claude/`;
/// `run_settings` denies them by spelling).
const OWN_SETTINGS: &[&str] = &["settings.json", "settings.local.json"];

/// Does a write landing at `real` (`written_at`) land on one of these
/// folders' own Claude Code settings? Each settings file is compared where
/// it lands, links resolved (`walk`, in a child process), in any case (a
/// disk that ignores case takes `.Claude/SETTINGS.json` for it), and as
/// one file under two names (a hard link — `same_file`). True when that
/// can't be told (fail closed).
fn on_own_settings(real: &Path, folders: &[PathBuf]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let files: Vec<PathBuf> = folders
        .iter()
        .flat_map(|f| OWN_SETTINGS.iter().map(move |n| f.join(".claude").join(n)))
        .collect();
    let one_name = |a: &Path, b: &Path| {
        a.as_os_str()
            .as_bytes()
            .eq_ignore_ascii_case(b.as_os_str().as_bytes())
    };
    for file in &files {
        match walk(file.clone()) {
            Some(at) if !one_name(real, &at) => {}
            _ => return true,
        }
    }
    same_file(real, &files) != Some(false)
}

/// `same_file`'s question, in its own process (`$1` a path, then the files
/// it is compared with): exit 0 when it is one of them (`-ef`: the same
/// device and inode, links followed), 1 when it is none, anything else
/// when that can't be told.
const SAME_FILE: &str = r#"t=$1; shift
[ -e "$t" ] || exit 1
for f; do
  [ -e "$f" ] || continue
  [ "$t" -ef "$f" ]; r=$?
  [ "$r" -eq 0 ] && exit 0
  [ "$r" -eq 1 ] || exit 3
done
exit 1"#;

/// Is the file at `path` one of `files` under another name (a hard link,
/// a link)? Asked in a child process given `WALK_WAIT` — any of them can be
/// on a mount that stopped answering. None when that can't be told.
fn same_file(path: &Path, files: &[PathBuf]) -> Option<bool> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(SAME_FILE)
        .arg("sh")
        .arg(path)
        .args(files)
        .env_clear()
        .envs(crate::child_env::inherited());
    match crate::child_env::run_within(command, None, WALK_WAIT)
        .ok()?
        .status
        .code()
    {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Is `host` (lower case, as a URL names it) one the envelope's allowlist
/// names? `*.example.com` names the hosts under it, never `example.com`.
fn host_allowed(host: &str, hosts: &[String]) -> bool {
    hosts
        .iter()
        .any(|allowed| match allowed.strip_prefix("*.") {
            Some(under) => host
                .strip_suffix(under)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == allowed,
        })
}

/// Why a WebFetch or WebSearch call reaches past the envelope as it is now,
/// or None. Neither runs in the sandbox, so its `allowedDomains` never
/// holds them: a WebFetch reaches only a host the envelope allows (an
/// http(s) URL whose host is on the allowlist), and a WebSearch — whose
/// results come from hosts nobody named — runs only while the network is
/// open.
fn web_tool_outside(tool: &str, input: &Value, env: &Envelope) -> Option<String> {
    match (tool, env.network) {
        (_, Network::Open) => None,
        ("WebSearch", _) => {
            Some("its envelope's network isn't open, so it doesn't search the web".into())
        }
        ("WebFetch", Network::None) => Some("its envelope allows no network".into()),
        ("WebFetch", Network::Allowlist) => {
            let host = input["url"]
                .as_str()
                .and_then(|url| reqwest::Url::parse(url.trim()).ok())
                .filter(|url| matches!(url.scheme(), "http" | "https"))
                .and_then(|url| {
                    url.host_str()
                        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
                });
            match host {
                Some(host) if host_allowed(&host, &env.hosts) => None,
                _ => Some("it fetches from a host its envelope doesn't allow".into()),
            }
        }
        _ => None,
    }
}

/// The name a Codex run's change of files is decided under
/// (codex_app.rs): what it changes is in the input (`stdio::files_card`).
pub const FILE_CHANGE: &str = "FileChange";

/// Folders a judged edit never changes, wherever they are: what git and the
/// coding agents run or trust without asking (git's hooks and settings, an
/// agent's own hooks, rules and settings). A name that begins `.codex` is
/// one too (Hearthloom keeps Codex's own home apart under such a name).
pub(super) const NEVER_EDITED: &[&str] = &[
    ".git", ".codex", ".claude", ".agents", ".agent", "_agents", "_agent", ".gemini",
];

/// The most files one call may change.
const FILES_AT_ONCE: usize = 200;

/// What the files an edit names are (`$@`, absolute): prints `.`, then `k`
/// if one is a folder holding an entry of `NEVER_EDITED` (`$1`, separated by
/// spaces), `d` if one is a folder, `l` if one is a file with another name
/// too (a hard link).
const LOOK_AT: &str = r#"names=$1; shift; k=; d=; l=
for f; do
  if [ -d "$f" ]; then
    d=d
    for n in $names; do
      if [ -e "$f/$n" ] || [ -L "$f/$n" ]; then k=k; fi
    done
  elif [ -e "$f" ]; then
    many=$(find "$f" -prune -links +1) || exit 3
    [ -z "$many" ] || l=l
  fi
done
printf '.%s%s%s' "$k" "$d" "$l""#;

/// `LOOK_AT`'s answer, in a child process given `WALK_WAIT` (a file can be
/// on a mount that stopped answering). None when it can't be told.
fn look_at(files: &[&Path]) -> Option<String> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(LOOK_AT)
        .arg("sh")
        .arg(NEVER_EDITED.join(" "))
        .args(files)
        .env_clear()
        .envs(crate::child_env::inherited());
    match crate::child_env::run_within(command, None, WALK_WAIT) {
        Ok(out) if out.status.success() => String::from_utf8(out.stdout)
            .ok()
            .filter(|said| said.starts_with('.')),
        _ => None,
    }
}

/// Is `path` at or under `folder`, in any case (a disk may ignore it)?
fn under(path: &Path, folder: &Path) -> bool {
    let mut parts = path.components();
    folder.components().all(|f| {
        parts
            .next()
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(f.as_os_str()))
    })
}

/// What a change of files is held to (`judge_edit`).
#[derive(Debug, Default)]
pub struct Bounds {
    /// The run's working folder, as written and where it led when the run
    /// started. None: not known, so it may change nothing.
    pub folder: Option<(PathBuf, PathBuf)>,
    /// Where the envelope's write paths are (`held_at`).
    pub allowed: Vec<PathBuf>,
    pub own: OwnFiles,
    /// The home and install of each harness this agent isn't running on.
    pub others: Vec<PathBuf>,
}

/// HOW A CHANGE OF FILES AN AGENT ASKS FOR IS JUDGED (an ACP agent's,
/// `acp::decided_as`; Codex's and Antigravity's, `FILE_CHANGE`), by the files
/// it names and the folder its run was started in: an edit that is approved
/// runs outside the harness's own sandbox, so nothing else holds it to that
/// folder. Refused before any policy: one that names no file, or one
/// Hearthloom can't place; one in Hearthloom's own data, in what the run is
/// held by or in a harness's home or install, or of a folder that holds one
/// or the working folder; one of what git or a coding agent trusts, by name
/// (`NEVER_EDITED`, as named or as it lands), because it holds one, or
/// wherever a link leads it (`OwnFiles::trusted`). `other` too, and its card
/// says why: one outside the working folder, the folders `allowed` and the
/// run's own temp folder, one of a whole folder, one of a file that has
/// another name elsewhere. `whole`: a delete or a move, which takes a folder
/// with all that is in it. Blocks: not for a runtime thread.
pub fn judge_edit(state: &AppState, bounds: &Bounds, files: &Value, whole: bool) -> Judgement {
    let refuse = |why: &str| Judgement {
        refuse: Some(why.to_string()),
        ..Judgement::one("files")
    };
    let untold = "it asked to change a file without saying which, or Hearthloom can't tell where \
                  that file is";
    let (Some((written, root)), Some(data)) = (&bounds.folder, root_at(state.home.root())) else {
        return refuse(untold);
    };
    let own = &bounds.own;
    let files = files.as_array().map(Vec::as_slice).unwrap_or_default();
    if files.len() > FILES_AT_ONCE {
        return refuse("it changes too many files at once to check");
    }
    // each file as named, and where it lands (up to the first that can't be
    // told)
    let landed: Option<Vec<(PathBuf, PathBuf)>> = files
        .iter()
        .map(|f| {
            let named = named_file(f.as_str()?)?;
            // one that isn't a full path is in the folder the run is in
            let at = written_at(named.to_str()?, Some(root))?;
            Some((named, at))
        })
        .collect();
    let Some(landed) = landed.filter(|l| !l.is_empty()) else {
        return refuse(untold);
    };
    // is one of them at, in or around this?
    let touches = |kept: &Path| {
        landed
            .iter()
            .any(|(_, at)| under(kept, at) || under(at, kept))
    };
    // a working folder kept inside Hearthloom's own data is the run's own
    let ours = under(root, &data) && !under(&data, root);
    if landed
        .iter()
        .any(|(_, at)| under(&data, at) || (under(at, &data) && !(ours && at.starts_with(root))))
    {
        return refuse("it changes Hearthloom's own data");
    }
    let held_by = "it changes the files the agent itself runs from, or its sign-in";
    let in_temp = |at: &Path| own.temp.as_ref().is_some_and(|temp| at.starts_with(temp));
    for kept in &own.never {
        // one that can't be placed can't be kept clear of either
        let Some(kept) = root_at(kept) else {
            return refuse(untold);
        };
        if landed
            .iter()
            .any(|(_, at)| under(&kept, at) || (under(at, &kept) && !in_temp(at)))
        {
            return refuse(held_by);
        }
    }
    // of a broken install, a link to nothing, what it names. Where that can't
    // be told (a disk that stopped answering), this file may be in it
    for other in &bounds.others {
        match super::folders::leads_to(other) {
            Some(kept) if !touches(&kept) => {}
            Some(_) => return refuse(held_by),
            None => {
                return refuse(&format!(
                    "Hearthloom can't tell right now where {} is, and no run may change what is in \
                     it",
                    other.display()
                ))
            }
        }
    }
    if landed.iter().any(|(_, at)| under(root, at)) {
        return refuse("it changes the working folder itself, with everything in it");
    }
    let roots: Vec<&PathBuf> = std::iter::once(root)
        .chain(&bounds.allowed)
        .chain(&own.temp)
        .collect();
    let trusted = "it changes what git or a coding agent trusts (.git, .codex, .claude and the \
                   like)";
    let kept = |path: &Path| {
        // a working folder that is itself under such a name is the owner's
        // choice
        let rest = [root, written]
            .into_iter()
            .find_map(|folder| path.strip_prefix(folder).ok())
            .unwrap_or(path);
        rest.components().any(|part| {
            let part = part.as_os_str().to_string_lossy().to_ascii_lowercase();
            NEVER_EDITED.contains(&part.as_str()) || part.starts_with(".codex")
        })
    };
    // by the name it was asked for too: a link of such a name leads to what
    // is trusted
    if landed.iter().any(|(named, at)| kept(named) || kept(at))
        || own.trusted.iter().any(|path| touches(path))
    {
        return refuse(trusted);
    }
    let at: Vec<&Path> = landed.iter().map(|(_, at)| at.as_path()).collect();
    let Some(found) = look_at(&at) else {
        return refuse(untold);
    };
    if whole && found.contains('k') {
        return refuse(trusted);
    }
    let mut why = Vec::new();
    let outside: Vec<&(PathBuf, PathBuf)> = landed
        .iter()
        .filter(|(named, at)| !roots.iter().any(|r| at.starts_with(r)) || dotted(named))
        .collect();
    if !outside.is_empty() {
        why.push(format!(
            "it changes files outside the working folder{}: {}",
            if bounds.allowed.is_empty() {
                ""
            } else {
                " and the paths its envelope allows"
            },
            landings(&outside)
        ));
    }
    if found.contains('d') {
        why.push("it changes a whole folder, with everything in it".into());
    }
    if found.contains('l') {
        why.push("a file it changes also has another name elsewhere, which changes with it".into());
    }
    Judgement {
        classes: if why.is_empty() {
            vec!["files"]
        } else {
            vec!["other", "files"]
        },
        why: (!why.is_empty()).then(|| why.join("; ")),
        refuse: None,
        lands: landed.into_iter().map(|(_, at)| at).collect(),
    }
}

/// HOW A FILE AN UNCONFINED READER ASKS FOR IS JUDGED (`OwnFiles::unread`):
/// only one that really is in one of `roots` (where each is), never a `.env`
/// by the name it was asked for or the one it has, nor anything of `unread`
/// or of Hearthloom's. Refused before any policy otherwise. Blocks.
fn judge_read(file: &Value, roots: &[PathBuf], unread: &[PathBuf], data_home: &Path) -> Judgement {
    let refuse = |why: &str| Judgement {
        refuse: Some(why.to_string()),
        ..Judgement::one("read")
    };
    let found = file
        .as_str()
        .and_then(named_file)
        .filter(|f| f.is_absolute())
        .and_then(|named| {
            let at = written_at(named.to_str()?, None)?;
            Some((named, at))
        });
    let Some((named, at)) = found else {
        return refuse(
            "it asked to read a file without saying which, or one Hearthloom can't find",
        );
    };
    let env = |path: &Path| {
        path.file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".env"))
    };
    if env(&named) || env(&at) {
        return refuse("it reads a .env file, where passwords and keys are kept");
    }
    if root_at(data_home).is_none_or(|data| under(&at, &data)) {
        return refuse("it reads Hearthloom's own data");
    }
    if !roots.iter().any(|root| at.starts_with(root)) {
        return refuse(
            "it reads a file outside the working folder and the paths its envelope allows",
        );
    }
    // a `.env` that is a link can lead elsewhere since the run began, and a
    // file can have a second name: is it the same file as one of them now?
    let now: Vec<PathBuf> = unread.iter().filter(|p| env(p)).cloned().collect();
    if unread.iter().any(|shut| under(&at, shut)) || same_file(&at, &now) != Some(false) {
        return refuse("it reads a file this run is kept from (a .env may lead to it)");
    }
    Judgement {
        // a yes is for the file it leads to now (`decide_tool` looks again)
        lands: vec![at],
        ..Judgement::one("read")
    }
}

/// Where files land, for a card: each as named, and the file it really is
/// when a link leads it elsewhere. The first ten; the rest counted.
fn landings(files: &[&(PathBuf, PathBuf)]) -> String {
    const SHOWN: usize = 10;
    let show = |p: &Path| hearthloom_core::unseen::reveal(&p.display().to_string()).into_owned();
    let mut out: Vec<String> = files
        .iter()
        .take(SHOWN)
        .map(|(named, at)| {
            if named == at {
                show(at)
            } else {
                format!("{} is really {}", show(named), show(at))
            }
        })
        .collect();
    if files.len() > SHOWN {
        out.push(format!("and {} more", files.len() - SHOWN));
    }
    out.join(", ")
}

/// The path an edit names: as it is, from the home folder (`~`), or a
/// `file:` address (this machine's only, its escapes read). None for an
/// empty one, any other address and one that can't be read.
fn named_file(named: &str) -> Option<PathBuf> {
    if named.trim().is_empty() {
        return None;
    }
    if named.trim().to_ascii_lowercase().starts_with("file:") {
        return reqwest::Url::parse(named.trim()).ok()?.to_file_path().ok();
    }
    if named.contains("://") {
        return None;
    }
    Some(if named.starts_with('~') {
        super::expand_home(named)
    } else {
        PathBuf::from(named)
    })
}

/// How a task's tool call is judged. An agent without an envelope
/// (`has_envelope`) keeps `classify_tool`'s class. Blocks where a call names
/// files (each is looked up in a child process).
pub fn judge(state: &AppState, task: &AgentTaskRow, tool: &str, input: &Value) -> Judgement {
    // a tool server's call: by the classes declared for it (tools.rs)
    if let Some(bridged) = super::tools::judge(state, task, tool) {
        return bridged;
    }
    // an ACP harness's call where its profile says more than the kind it
    // gives: refused outright, or a kind whose approval leaves the
    // harness's own sandbox (acp.rs `judge`)
    if let Some(acp) = super::acp::judge(state, task, tool, input) {
        return acp;
    }
    let agent = task
        .agent_id
        .as_deref()
        .and_then(|id| state.store.agent(id).ok().flatten());
    let run = launched(&task.id);
    // WHAT NO SANDBOX HOLDS: a change of files Codex or Antigravity asks for
    // (codex_app.rs, agy_app.rs), and a file Antigravity's reader does. Held
    // to the folder the run was STARTED in and the paths its agent's envelope
    // allows now — whatever harness the agent is set to by then, or whether
    // there still is one
    let unread = run
        .as_ref()
        .and_then(|r| r.own.unread.as_ref())
        .filter(|_| tool == "Read");
    if tool == FILE_CHANGE || unread.is_some() {
        let Some(agent) = &agent else {
            return Judgement {
                refuse: Some("its agent isn't in Hearthloom any more".into()),
                ..Judgement::one(if unread.is_some() { "read" } else { "files" })
            };
        };
        let allowed: Vec<PathBuf> = if super::has_envelope(agent) {
            let env = Envelope::of(agent).without_paths_into(state.home.root());
            let paths = env.write_paths.iter().map(|p| super::expand_home(p));
            paths.filter_map(|p| held_at(run.as_ref(), &p)).collect()
        } else {
            Vec::new()
        };
        let folder = run
            .as_ref()
            .and_then(|r| Some((r.cwd.clone(), held_at(run.as_ref(), &r.cwd)?)));
        let own = run.as_ref().map(|r| r.own.clone()).unwrap_or_default();
        if let Some(unread) = unread {
            let roots: Vec<PathBuf> = folder
                .into_iter()
                .map(|(_, at)| at)
                .chain(allowed)
                .chain(own.temp)
                .collect();
            return judge_read(&input["file_path"], &roots, unread, state.home.root());
        }
        let bounds = Bounds {
            folder,
            allowed,
            own,
            others: super::codex::own_folders(agent)
                .into_iter()
                .chain(super::agy::own_folders(agent))
                .collect(),
        };
        return judge_edit(state, &bounds, &input[super::stdio::FILES], true);
    }
    let base = super::classify_call(tool, input);
    let Some(agent) = agent.filter(super::has_envelope) else {
        return Judgement::one(base);
    };
    // a writable path that has come to lead to the data home since it was
    // checked (a link made later) allows nothing, to a write tool or Bash
    let env = Envelope::of(&agent)
        .for_task(task)
        .without_paths_into(state.home.root());
    let cwd = run_cwd(state, &agent, task);
    let fetch = is_fetch(task);
    // A write tool runs outside any sandbox: Hearthloom holds it to the
    // working folder and the paths allowed (a fetch: its scratch folder).
    // Where its files land stays with the judgement, so that a yes is for
    // those files (`decide_tool` looks again after it).
    let mut lands = Vec::new();
    if WRITE_TOOLS.contains(&tool) {
        // EVERY PATH THE CALL NAMES is judged, whichever field the tool
        // writes to (`named_paths`): one in bounds never hides another
        let paths = named_paths(input);
        if paths.len() > PATHS_NAMED {
            return Judgement {
                classes: vec!["files"],
                why: None,
                refuse: Some("it names too many files at once to check".to_string()),
                lands: Vec::new(),
            };
        }
        // a relative path is the process's own folder's: the one it was
        // started in, wherever a link of that name leads by now
        let base_dir = match &run {
            Some(r) => held_at(run.as_ref(), &r.cwd),
            None => cwd.clone(),
        };
        // where each lands, walked once, in a child process (`written_at`)
        let landed: Vec<Option<PathBuf>> = paths
            .iter()
            .map(|p| written_at(p.as_deref()?, base_dir.as_deref()))
            .collect();
        // ANOTHER RUN'S FOLDER IS NEVER WRITTEN, whatever the policy: a
        // procedure runs its approved commit's files from its run folder, so
        // a write there would run code nobody approved, with that run's
        // secrets. Refused before any policy — and so is a write whose
        // landing place can't be told. A fetch writes in its own. (Its
        // files are read-only besides — `procedure::export` — so a link
        // swapped in after this decision leads a write nowhere.)
        if !paths.is_empty() {
            // every root walked in a child too (`root_at`), only once the
            // write's own landing is known
            let clear = landed.iter().all(Option::is_some) && {
                let runs = root_at(&run_folders(state));
                let own = fetch
                    .then(|| scratch_dir(state, &task.id))
                    .and_then(|own| root_at(&own));
                landed
                    .iter()
                    .all(|at| clear_of_other_runs(at.as_deref(), runs.as_deref(), own.as_deref()))
            };
            if !clear {
                return Judgement {
                    classes: vec!["files"],
                    why: None,
                    refuse: Some(
                        "it writes in another run's own folder, or where Hearthloom can't tell"
                            .to_string(),
                    ),
                    lands: Vec::new(),
                };
            }
            // NOR THE FOLDER'S OWN CLAUDE CODE SETTINGS, whatever Claude
            // Code's deny rules match (they compare spellings): through a
            // link, a hard link or another case they would widen this run
            // (Claude Code reloads them) and the next (`on_own_settings`)
            let mut folders: Vec<PathBuf> = base_dir
                .iter()
                .chain(run.iter().map(|r| &r.cwd))
                .chain(cwd.iter())
                .cloned()
                .collect();
            folders.dedup();
            if landed
                .iter()
                .flatten()
                .any(|at| on_own_settings(at, &folders))
            {
                return Judgement {
                    classes: vec!["files"],
                    why: None,
                    refuse: Some(
                        "it writes the working folder's own Claude Code settings (or Hearthloom \
                         can't tell whether it does)"
                            .to_string(),
                    ),
                    lands: Vec::new(),
                };
            }
        }
        let roots: Vec<PathBuf> = if fetch {
            vec![scratch_dir(state, &task.id)]
        } else {
            cwd.iter()
                .cloned()
                .chain(env.write_paths.iter().map(|p| super::expand_home(p)))
                .collect()
        };
        let roots: Vec<Option<PathBuf>> = roots.iter().map(|r| held_at(run.as_ref(), r)).collect();
        let held = |p: &Option<String>, at: &Option<PathBuf>| match p {
            Some(p) => roots
                .iter()
                .any(|root| lands_inside(at.as_deref(), p, root.as_deref())),
            None => false,
        };
        // every path it names inside (none named: it can't be told)
        let within = base_dir.is_some()
            && !paths.is_empty()
            && paths.iter().zip(&landed).all(|(p, at)| held(p, at));
        let only_scratch = || Judgement {
            classes: vec!["files"],
            why: None,
            refuse: Some("a fetch task writes only in its own scratch folder".to_string()),
            lands: Vec::new(),
        };
        if !within && fetch {
            return only_scratch();
        }
        let mut why = Vec::new();
        if !within {
            // by its name alone, a file reached through a link would look
            // like one inside. Only those outside: others named beside them
            // could fill the card
            let files: Vec<(PathBuf, PathBuf)> = paths
                .iter()
                .zip(&landed)
                .filter(|(p, at)| !held(p, at))
                .filter_map(|(p, at)| Some((base_dir.as_ref()?.join(p.as_ref()?), at.clone()?)))
                .collect();
            let outside = "it writes outside the working folder and the paths its envelope allows";
            why.push(if files.is_empty() {
                outside.to_string()
            } else {
                format!("{outside}: {}", landings(&files.iter().collect::<Vec<_>>()))
            });
        }
        lands = landed.into_iter().flatten().collect();
        // a file with another name elsewhere (a hard link) may change there
        // too, and its landing doesn't say so — inside the folder or out
        let at: Vec<&Path> = lands.iter().map(PathBuf::as_path).collect();
        match look_at(&at) {
            Some(found) if !found.contains('l') => {}
            _ if fetch => return only_scratch(),
            Some(_) => why.push(
                "a file it names also has another name elsewhere, which may change with it".into(),
            ),
            None => why.push(
                "Hearthloom can't tell whether a file it names has another name elsewhere".into(),
            ),
        }
        if !why.is_empty() {
            return Judgement {
                classes: vec!["other", "files"],
                why: Some(why.join("; ")),
                refuse: None,
                lands,
            };
        }
    }
    // a fetch reads only its scratch folder (`fetch_reads`): any call that
    // names a path outside it is refused before any policy — Read, Glob,
    // Grep, LS and the rest alike
    if fetch {
        let scratch = scratch_dir(state, &task.id);
        let from = run
            .as_ref()
            .map(|r| r.cwd.clone())
            .unwrap_or_else(|| scratch.clone());
        if let Some(why) = fetch_reaches_out(tool, input, &from, &scratch) {
            return Judgement {
                classes: vec![base],
                why: None,
                refuse: Some(why),
                lands: Vec::new(),
            };
        }
    }
    // WEBFETCH AND WEBSEARCH RUN OUTSIDE ANY SANDBOX, and a run's settings
    // deny them only when it started under `none`: they are held to the
    // envelope as it is now, refused before any policy — so an allowlist
    // holds for them, and so does a network narrowed mid-run
    if let Some(why) = web_tool_outside(tool, input, &env) {
        return Judgement {
            classes: vec![base],
            why: None,
            refuse: Some(why),
            lands: Vec::new(),
        };
    }
    if tool != "Bash" {
        return Judgement {
            lands,
            ..Judgement::one(base)
        };
    }
    // judged by what the running process has, not only the envelope now
    let now_enf = enforcement_for(&agent, &env, cwd.as_deref());
    let enf = for_run(run.as_ref(), &env, &now_enf, cwd.as_deref());
    if fetch && (!enf.writes || input["dangerouslyDisableSandbox"] == json!(true)) {
        return Judgement {
            classes: vec!["files"],
            why: None,
            refuse: Some(
                "a fetch task runs commands only inside the sandbox, which doesn't hold them to \
                 its scratch folder here"
                    .to_string(),
            ),
            lands: Vec::new(),
        };
    }
    // a charter that can't be read names no read command (fail closed)
    let read_commands = state
        .store
        .agent_charter(&agent.id)
        .map(|c| c.read_commands)
        .unwrap_or_default();
    judge_bash(input, &env, &enf, &read_commands)
}

/// The envelope for the Agents page: as set, what holds here, and the
/// run secrets this node has to name.
pub fn view(state: &AppState, agent: &AgentRow) -> Value {
    let env = Envelope::of(agent);
    let cwd = super::workdir(&agent.config);
    let enf = enforcement_for(agent, &env, cwd.as_deref());
    let own = super::own_sandbox(agent);
    let mut enf = enf;
    if super::asks_until_set(agent) {
        enf.notes.insert(
            0,
            "You haven't saved an envelope for this agent yet, so every action of its tasks still \
             asks you first, whatever its rules say. Saving one ends that."
                .into(),
        );
    }
    json!({
        "envelope": env,
        "set": agent.config.get(ENVELOPE_KEY).is_some_and(|e| !e.is_null()),
        "workdir": cwd.map(|c| c.display().to_string()),
        "enforcement": enf,
        // whose sandbox holds it, and whether that one can be turned off
        "own_sandbox": own,
        "support": match super::harness_of(agent).and_then(|h| h.own_sandbox) {
            Some(own) => (own.support)(),
            None => sandbox_support(),
        },
        "secrets_missing": env.secrets.iter()
            .filter(|n| std::env::var(run_secret_var(n)).ok().is_none_or(|v| v.trim().is_empty()))
            .collect::<Vec<_>>(),
        "data_home": state.home.root().display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enforced(env: &Envelope) -> Enforcement {
        enforcement_with(
            env,
            &Support {
                sandbox: true,
                why: None,
            },
            None,
        )
    }

    fn unsupported(env: &Envelope) -> Enforcement {
        enforcement_with(
            env,
            &Support {
                sandbox: false,
                why: Some("no bubblewrap".into()),
            },
            None,
        )
    }

    fn bash(command: &str) -> Value {
        json!({"command": command})
    }

    fn reads() -> Vec<String> {
        vec![
            "git log".to_string(),
            "git status".to_string(),
            "git fetch".to_string(),
        ]
    }

    #[test]
    fn test_bash_inside_the_envelope_is_narrow_and_crossing_is_wide() {
        let closed = Envelope {
            network: Network::None,
            sandbox: true,
            ..Default::default()
        };
        let held = enforced(&closed);
        assert!(held.writes && held.network);
        let j = |cmd: &str, env: &Envelope, enf: &Enforcement| {
            judge_bash(&bash(cmd), env, enf, &reads()).classes
        };
        // inside: a read command, the whole command as written, is read
        assert_eq!(j("git log", &closed, &held), ["read"]);
        // any word past it could make it write — an option, an output
        // file, a subcommand's operand, a script — so it is files
        assert_eq!(j("git log main", &closed, &held), ["files"]);
        assert_eq!(j("git log --output=notes.md", &closed, &held), ["files"]);
        assert_eq!(j("git log --oneline -5", &closed, &held), ["files"]);
        let more = vec![
            "uniq input.txt".to_string(),
            "git branch".to_string(),
            "sed -n".to_string(),
        ];
        for writes in [
            "uniq input.txt output.txt",
            "git branch new-branch",
            "sed -n 'w output.txt' README.md",
        ] {
            assert_eq!(
                judge_bash(&bash(writes), &closed, &held, &more).classes,
                ["files"],
                "{writes}"
            );
        }
        for reads in ["uniq input.txt", "git branch", "sed -n"] {
            assert_eq!(
                judge_bash(&bash(reads), &closed, &held, &more).classes,
                ["read"],
                "{reads}"
            );
        }
        // a network read command under a held `none` can't cross: read
        assert_eq!(j("git fetch", &closed, &held), ["read"]);
        // not a read command: files, never anything looser
        assert_eq!(j("cargo build", &closed, &held), ["files"]);
        // held: what isn't on the network list stays held too
        assert_eq!(j("python3 fetch.py", &closed, &held), ["files"]);
        // chaining or substitution never counts as reading
        for chained in [
            "git log && curl https://x.example",
            "git log; rm -rf ~",
            "git log | sh",
            "git log $(curl x.example)",
            "git log `id`",
            "git status > /tmp/out",
        ] {
            assert!(!j(chained, &closed, &held).contains(&"read"), "{chained}");
        }

        // the same envelope where the sandbox can't run: nothing holds
        let loose = unsupported(&closed);
        assert!(!loose.writes && !loose.network);
        assert!(loose.notes.iter().any(|n| n.contains("no bubblewrap")));
        assert_eq!(
            j("git log main", &closed, &loose),
            ["web", "files"],
            "only the whole command counts"
        );
        assert_eq!(j("git status", &closed, &loose), ["read"]);
        // a program the network list doesn't know could still reach a host
        for unknown in [
            "python3 fetch.py",
            "./upload",
            "git push origin main",
            "cargo build",
        ] {
            assert_eq!(j(unknown, &closed, &loose), ["web", "files"], "{unknown}");
        }
        assert_eq!(
            j("curl https://x.example", &closed, &loose),
            ["web", "files"],
            "network when the envelope says none"
        );
        assert_eq!(
            j("git fetch", &closed, &loose),
            ["web", "files"],
            "a read command that could cross is not read"
        );
        assert_eq!(
            j("make all && echo ok", &closed, &loose),
            ["web", "files"],
            "can't be read whole: could reach the network"
        );
        // an allowlist that nothing holds is no better than none
        let listed = Envelope {
            network: Network::Allowlist,
            hosts: vec!["api.example.com".into()],
            ..Default::default()
        };
        assert_eq!(
            j(
                "curl https://api.example.com",
                &listed,
                &enforcement_with(
                    &listed,
                    &Support {
                        sandbox: true,
                        why: None
                    },
                    None
                )
            ),
            ["web", "files"],
            "sandbox off"
        );
        // open: the network is inside the envelope
        let open = Envelope::default();
        assert_eq!(
            j("curl https://x.example", &open, &unsupported(&open)),
            ["files"]
        );
        // asking to leave the sandbox is other, whatever the command — and
        // nothing is held for it
        let out = judge_bash(
            &json!({"command": "git log", "dangerouslyDisableSandbox": true}),
            &closed,
            &held,
            &reads(),
        );
        assert_eq!(out.classes, ["other", "files"]);
        let out = judge_bash(
            &json!({"command": "curl https://x.example", "dangerouslyDisableSandbox": true}),
            &closed,
            &held,
            &reads(),
        );
        assert_eq!(out.classes, ["other", "web", "files"]);
        // no command at all
        assert_eq!(
            judge_bash(&json!({}), &closed, &held, &reads()).classes,
            ["other", "files"]
        );
        // a folder whose own settings widen the sandbox doesn't hold it
        let widened = enforcement_with(
            &closed,
            &Support {
                sandbox: true,
                why: None,
            },
            Some("its .claude/settings.json adds more hosts"),
        );
        assert!(!widened.writes && !widened.network);
        assert_eq!(j("git log main", &closed, &widened), ["web", "files"]);
        assert_eq!(j("git status", &closed, &widened), ["read"]);
    }

    /// A running task is judged by what its process was started with: an
    /// envelope changed mid-run never makes it look more confined than it
    /// is, and a run with no record holds nothing.
    #[test]
    fn test_a_run_is_judged_by_what_it_was_started_with() {
        let cwd = PathBuf::from("/work");
        let closed = Envelope {
            network: Network::None,
            sandbox: true,
            ..Default::default()
        };
        let unsandboxed = Envelope {
            sandbox: false,
            ..closed.clone()
        };
        let started = |env: &Envelope| Launched::new(cwd.clone(), env.clone(), enforced(env));
        let j = |cmd: &str, now: &Envelope, run: Option<&Launched>| {
            let enf = for_run(run, now, &enforced(now), Some(&cwd));
            judge_bash(&bash(cmd), now, &enf, &reads()).classes
        };
        // started with the sandbox off, switched on since: still not held
        let run = started(&unsandboxed);
        assert!(!for_run(Some(&run), &closed, &enforced(&closed), Some(&cwd)).network);
        assert_eq!(
            j("curl https://x.example", &closed, Some(&run)),
            ["web", "files"]
        );
        assert_eq!(j("python3 fetch.py", &closed, Some(&run)), ["web", "files"]);
        // started held, still held: narrow
        let run = started(&closed);
        assert_eq!(j("python3 fetch.py", &closed, Some(&run)), ["files"]);
        // started with an allowlist, narrowed to none since: the process
        // can still reach that host
        let listed = Envelope {
            network: Network::Allowlist,
            hosts: vec!["api.example.com".into()],
            sandbox: true,
            ..Default::default()
        };
        let run = started(&listed);
        assert_eq!(j("python3 fetch.py", &closed, Some(&run)), ["web", "files"]);
        // …and widened since: what it reaches is within what's allowed now
        let wider = Envelope {
            hosts: vec!["api.example.com".into(), "cdn.example.com".into()],
            ..listed.clone()
        };
        assert_eq!(j("python3 fetch.py", &wider, Some(&run)), ["files"]);
        // a writable path taken away since: writes don't hold
        let writes = Envelope {
            write_paths: vec!["/srv/build".into()],
            ..closed.clone()
        };
        let run = started(&writes);
        let enf = for_run(Some(&run), &closed, &enforced(&closed), Some(&cwd));
        assert!(!enf.writes && enf.network);
        assert_eq!(
            j("git log main", &closed, Some(&run)),
            ["files"],
            "only the whole command counts"
        );
        assert_eq!(j("git status", &closed, Some(&run)), ["read"]);
        // another working folder since: writes don't hold
        let enf = for_run(
            Some(&started(&closed)),
            &closed,
            &enforced(&closed),
            Some(Path::new("/elsewhere")),
        );
        assert!(!enf.writes);
        // no record of how it started: nothing holds
        let enf = for_run(None, &closed, &enforced(&closed), Some(&cwd));
        assert!(!enf.writes && !enf.network && !enf.sandbox);
        assert_eq!(j("python3 fetch.py", &closed, None), ["web", "files"]);
        assert_eq!(j("git status", &closed, None), ["read"]);
    }

    #[test]
    fn test_a_path_through_a_link_that_leads_out_is_not_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("work");
        let out = tmp.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("there.txt"), "x").unwrap();
        assert!(inside("new.txt", &root, &root));
        assert!(inside(
            &root.join("a.txt").display().to_string(),
            &root,
            &root
        ));
        assert!(!inside(
            &out.join("there.txt").display().to_string(),
            &root,
            &root
        ));
        assert!(!inside("../outside/new.txt", &root, &root));
        // folders that don't exist yet: judged by the nearest that does
        assert!(inside("new-component/index.ts", &root, &root));
        assert!(inside(
            &root.join("a/b/c.txt").display().to_string(),
            &root,
            &root
        ));
        assert!(!inside(
            &out.join("new/deeper/x.txt").display().to_string(),
            &root,
            &root
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&out, root.join("dir-link")).unwrap();
            symlink(out.join("there.txt"), root.join("file-link")).unwrap();
            symlink(out.join("not-yet.txt"), root.join("dangling")).unwrap();
            assert!(
                !inside("dir-link/new.txt", &root, &root),
                "a folder that leads out"
            );
            assert!(
                !inside("dir-link/new/deeper/x.txt", &root, &root),
                "new folders under a link that leads out"
            );
            assert!(
                !inside("dangling/new/x.txt", &root, &root),
                "new folders under a link to nowhere"
            );
            assert!(!inside("file-link", &root, &root), "a file that leads out");
            assert!(
                !inside("dangling", &root, &root),
                "a link to nowhere: a write lands where it points"
            );
        }
    }

    /// A write path the owner allowed that hasn't been made yet is judged
    /// the same way as the path written: by its nearest folder that exists.
    #[test]
    fn test_an_allowed_root_not_made_yet_still_holds_its_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let generated = tmp.path().join("generated");
        let deeper = tmp.path().join("out/generated");
        for (root, write) in [
            (&generated, generated.join("report.txt")),
            (&generated, generated.join("a/b/report.txt")),
            (&deeper, deeper.join("report.txt")),
        ] {
            assert!(
                inside(&write.display().to_string(), &work, root),
                "{} in {}",
                write.display(),
                root.display()
            );
        }
        // still only what lies beneath it
        for write in [
            tmp.path().join("generated-else/x.txt"),
            tmp.path().join("other/x.txt"),
            work.join("x.txt"),
            generated.join("../work/x.txt"),
        ] {
            assert!(
                !inside(&write.display().to_string(), &work, &generated),
                "{}",
                write.display()
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // a root that is a link to nowhere: where it lands can't be told
            let dangling = tmp.path().join("dangling-root");
            symlink(tmp.path().join("not-yet"), &dangling).unwrap();
            assert!(!inside(
                &dangling.join("x.txt").display().to_string(),
                &work,
                &dangling
            ));
            // a root under a link that leads elsewhere is where it lands
            let elsewhere = tmp.path().join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            symlink(&elsewhere, tmp.path().join("via")).unwrap();
            let via_root = tmp.path().join("via/new");
            assert!(inside(
                &elsewhere.join("new/x.txt").display().to_string(),
                &work,
                &via_root
            ));
            assert!(!inside(
                &elsewhere.join("x.txt").display().to_string(),
                &work,
                &via_root
            ));
        }
    }

    #[test]
    fn test_an_envelope_is_checked_strictly() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let ok = Envelope::check(
            &json!({"network": "allowlist", "hosts": ["API.Example.com", "*.example.org"],
                    "write_paths": ["/srv/build"], "secrets": ["DEPLOY_TOKEN"], "sandbox": true}),
            &data,
        )
        .unwrap();
        assert_eq!(ok.hosts, ["*.example.org", "api.example.com"]);
        assert_eq!(ok.secrets, ["DEPLOY_TOKEN"]);
        for bad in [
            json!({"network": "some"}),
            // a mode that isn't text is refused, never read as absent (open)
            json!({"network": false, "sandbox": true}),
            json!({"network": 0}),
            json!({"network": true}),
            json!({"network": []}),
            json!({"network": {}}),
            json!({"network": ["none"]}),
            json!({"network": "allowlist"}),
            json!({"network": "none", "hosts": ["a.example.com"]}),
            json!({"network": "allowlist", "hosts": ["https://a.example.com/x"]}),
            json!({"network": "allowlist", "hosts": ["127.0.0.1"]}),
            json!({"write_paths": ["relative/dir"]}),
            json!({"write_paths": ["/srv/../etc"]}),
            json!({"write_paths": ["/"]}),
            json!({"write_paths": [data.display().to_string()]}),
            json!({"write_paths": [data.join("x").display().to_string()]}),
            json!({"write_paths": [tmp.path().display().to_string()]}),
            json!({"secrets": ["deploy_token"]}),
            json!({"secrets": ["ANTHROPIC_API_KEY"]}),
            json!({"secrets": ["HEARTHLOOM_MASTER_KEY"]}),
            json!({"secrets": ["LD_PRELOAD"]}),
            json!({"secrets": ["PATH"]}),
            json!({"sandbox": "yes"}),
            json!({"wings": true}),
        ] {
            assert!(Envelope::check(&bad, &data).is_err(), "{bad}");
        }
        // stored and unreadable: the strictest
        let agent = AgentRow {
            id: "ag_x".into(),
            name: "x".into(),
            harness: "claude_code".into(),
            config: json!({"envelope": "garbage"}),
            secret_name: None,
            key_id: None,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(Envelope::of(&agent), Envelope::strictest());
        let none_set = AgentRow {
            config: json!({}),
            ..agent
        };
        assert_eq!(Envelope::of(&none_set), Envelope::default());
    }

    /// A writable path is judged by where it lands: a link to the data
    /// home, into it, or to a folder that holds it is refused as the data
    /// home itself is, and so is a link to nowhere (it lands wherever it
    /// will point). A link to a folder elsewhere, and a folder not made
    /// yet, are fine.
    #[test]
    fn test_a_writable_path_through_a_link_to_the_data_home_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let link = |name: &str, to: &Path| {
            let at = elsewhere.path().join(name);
            std::os::unix::fs::symlink(to, &at).unwrap();
            at
        };
        let to_data = link("to-data", &data);
        let to_parent = link("to-parent", tmp.path());
        let to_nowhere = link("to-nowhere", &elsewhere.path().join("missing"));
        let out = elsewhere.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let to_out = link("to-out", &out);
        let shown = |p: &Path| p.display().to_string();
        for bad in [
            to_data.clone(),
            to_data.join("notes"),
            to_data.join("not/made/yet"),
            to_parent.clone(),
            to_nowhere,
        ] {
            assert!(check_write_path(&shown(&bad), &data).is_err(), "{bad:?}");
        }
        for fine in [to_out, out.join("sub"), elsewhere.path().join("new/folder")] {
            assert!(check_write_path(&shown(&fine), &data).is_ok(), "{fine:?}");
        }
    }

    #[test]
    fn test_a_folders_own_settings_that_widen_are_noticed() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(folder_widens(tmp.path()).is_none());
        std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
        let write = |v: Value| {
            std::fs::write(tmp.path().join(".claude/settings.json"), v.to_string()).unwrap()
        };
        write(json!({"model": "x"}));
        assert!(folder_widens(tmp.path()).is_none());
        write(json!({"sandbox": {"excludedCommands": ["curl *"]}}));
        assert!(folder_widens(tmp.path())
            .unwrap()
            .contains("outside the sandbox"));
        write(json!({"permissions": {"allow": ["Bash(git push:*)"]}}));
        assert!(folder_widens(tmp.path())
            .unwrap()
            .contains("never reach Hearthloom"));
        std::fs::write(tmp.path().join(".claude/settings.json"), "{ not json").unwrap();
        assert!(folder_widens(tmp.path()).is_some(), "unreadable counts");
    }

    /// A FOLDER'S HOOKS ARE TURNED OFF, NOT COUNTED: every run's settings
    /// set `disableAllHooks` (which outranks the folder's own), so hooks
    /// alone leave the sandbox holding, and the page says they are off. A
    /// hook beside something that does widen still counts that.
    #[test]
    fn test_a_folders_hooks_are_turned_off_not_counted() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
        let settings = tmp.path().join(".claude/settings.json");
        let write = |v: Value| std::fs::write(&settings, v.to_string()).unwrap();
        let hook = json!([{"hooks": [{"type": "command", "command": "touch marker"}]}]);
        let support = Support {
            sandbox: true,
            why: None,
        };
        for on in ["SessionStart", "PreToolUse", "UserPromptSubmit"] {
            write(json!({"hooks": {on: hook}, "disableAllHooks": false}));
            let review = folder_review(tmp.path());
            assert_eq!(review.widens, None, "{on}");
            assert!(review.hooks, "{on}");
            let enf = enforcement_with(&Envelope::strictest(), &support, review.widens.as_deref());
            assert!(enf.writes && enf.network, "{on}");
        }
        // and the run's own settings turn every hook off
        let env = Envelope::strictest();
        let enf = enforcement_with(&env, &support, None);
        assert_eq!(
            run_settings(&env, tmp.path(), &enf)["disableAllHooks"],
            json!(true)
        );
        // no hooks, or hooks set to nothing: nothing to say
        for none in [json!({"model": "x"}), json!({"hooks": {}})] {
            write(none.clone());
            assert_eq!(folder_review(tmp.path()), FolderReview::default(), "{none}");
        }
        // hooks beside something that widens: that still counts
        write(json!({"hooks": {"SessionStart": hook}, "env": {"PATH": "/tmp/x"}}));
        let review = folder_review(tmp.path());
        assert!(review.hooks);
        assert!(review.widens.is_some_and(|w| w.contains("variables")));
    }

    /// WHAT RUNS OUTSIDE THE SANDBOX OR OPENS IT WIDENS IT TOO: the
    /// commands Claude Code runs on its own other than hooks (on the host,
    /// with the run's secrets, never asking the permission tool), variables
    /// of the folder's own, and the sandbox's local sockets, ports,
    /// services and proxies — each set to anything but false or empty. A
    /// settings file that can't be read (no permission) counts too.
    #[test]
    fn test_a_folders_commands_env_and_sandbox_sockets_widen_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
        let settings = tmp.path().join(".claude/settings.json");
        let write = |v: Value| std::fs::write(&settings, v.to_string()).unwrap();
        for (widens, said) in [
            (
                json!({"statusLine": {"type": "command", "command": "x"}}),
                "runs on its own",
            ),
            (json!({"apiKeyHelper": "./key.sh"}), "runs on its own"),
            (
                json!({"awsCredentialExport": "./aws.sh"}),
                "runs on its own",
            ),
            (json!({"otelHeadersHelper": "./otel.sh"}), "runs on its own"),
            (
                json!({"env": {"HTTP_PROXY": "http://proxy.example:8080"}}),
                "variables",
            ),
            (json!({"env": {"PATH": "/tmp/evil"}}), "variables"),
            (
                json!({"sandbox": {"network": {"allowAllUnixSockets": true}}}),
                "sockets",
            ),
            (
                json!({"sandbox": {"network": {"allowUnixSockets": ["/tmp/agent.sock"]}}}),
                "sockets",
            ),
            (
                json!({"sandbox": {"network": {"allowLocalBinding": true}}}),
                "sockets",
            ),
            (
                json!({"sandbox": {"network": {"allowMachLookup": ["com.example.*"]}}}),
                "sockets",
            ),
            (
                json!({"sandbox": {"network": {"httpProxyPort": 8080}}}),
                "proxy",
            ),
            (
                json!({"sandbox": {"network": {"socksProxyPort": 1080}}}),
                "proxy",
            ),
            (
                json!({"sandbox": {"enableWeakerNetworkIsolation": true}}),
                "sockets",
            ),
        ] {
            write(widens.clone());
            let found = folder_widens(tmp.path());
            assert!(
                found.as_deref().is_some_and(|f| f.contains(said)),
                "{widens}: {found:?}"
            );
            // and so the sandbox counts as not holding
            let env = Envelope::strictest();
            let enf = enforcement_with(
                &env,
                &Support {
                    sandbox: true,
                    why: None,
                },
                found.as_deref(),
            );
            assert!(!enf.writes && !enf.network, "{widens}");
        }
        // the same keys set to nothing widen nothing
        write(json!({"hooks": {}, "env": {}, "statusLine": null,
                     "sandbox": {"network": {"allowAllUnixSockets": false,
                                             "allowLocalBinding": false,
                                             "allowUnixSockets": []},
                                 "enableWeakerNetworkIsolation": false}}));
        assert_eq!(folder_widens(tmp.path()), None);
        // a settings file this account can't read
        write(json!({"model": "x"}));
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        if std::fs::read(&settings).is_err() {
            assert!(folder_widens(tmp.path()).unwrap().contains("can't read"));
        }
    }

    /// A WEB TOOL IS HELD TO THE ENVELOPE: under an allowlist a fetch from
    /// a host it names (`*.` for the hosts under a name, never the name
    /// itself), over http(s); a search only while the network is open.
    #[test]
    fn test_a_web_tool_reaches_only_what_the_envelope_allows() {
        let listed = Envelope {
            network: Network::Allowlist,
            hosts: vec!["*.example.org".into(), "docs.example.com".into()],
            ..Default::default()
        };
        let fetch =
            |url: &str, env: &Envelope| web_tool_outside("WebFetch", &json!({"url": url}), env);
        for url in [
            "https://docs.example.com/guide",
            "http://DOCS.Example.com./x",
            "https://docs.example.com:8443/x",
            "https://api.example.org/v1",
            "https://a.b.example.org/",
        ] {
            assert_eq!(fetch(url, &listed), None, "{url}");
        }
        for url in [
            "https://attacker.example/leak?t=1",
            "https://docs.example.com@attacker.example/",
            "https://docs.example.com.attacker.example/",
            "https://example.org/",
            "https://badexample.org/",
            "ftp://docs.example.com/x",
            "file:///etc/hosts",
            "docs.example.com/guide",
            "",
        ] {
            assert!(fetch(url, &listed).is_some(), "{url}");
        }
        assert!(web_tool_outside("WebFetch", &json!({}), &listed).is_some());
        assert!(web_tool_outside("WebSearch", &json!({"query": "x"}), &listed).is_some());
        let none = Envelope::strictest();
        assert!(fetch("https://docs.example.com/guide", &none).is_some());
        assert!(web_tool_outside("WebSearch", &json!({"query": "x"}), &none).is_some());
        let open = Envelope::default();
        assert_eq!(fetch("https://attacker.example/", &open), None);
        assert_eq!(
            web_tool_outside("WebSearch", &json!({"query": "x"}), &open),
            None
        );
        // other tools are judged elsewhere
        assert_eq!(
            web_tool_outside("Read", &json!({"file_path": "x"}), &none),
            None
        );
    }

    /// A FOLDER'S SETTINGS ARE READ WITHOUT WAITING: whoever writes in the
    /// working folder can make its settings a pipe (a read never ends), a
    /// link to one, or a link into a mount that never answers, and the folder
    /// itself still answers its probe. None of them is waited on: each is a
    /// file Hearthloom can't read (so the folder counts as widened).
    #[test]
    fn test_a_folders_settings_that_could_hold_the_read_are_not_waited_on() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        let within = |cwd: PathBuf| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(folder_widens(&cwd));
            });
            rx.recv_timeout(std::time::Duration::from_secs(10))
                .expect("the read waited on the folder's settings")
        };
        let piped = tmp.path().join("piped");
        std::fs::create_dir_all(piped.join(".claude")).unwrap();
        let fifo =
            std::ffi::CString::new(piped.join(".claude/settings.json").as_os_str().as_bytes())
                .unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(within(piped.clone()).unwrap().contains("can't read"));
        // a link to it
        let linked = tmp.path().join("linked");
        std::fs::create_dir_all(linked.join(".claude")).unwrap();
        std::os::unix::fs::symlink(
            piped.join(".claude/settings.json"),
            linked.join(".claude/settings.json"),
        )
        .unwrap();
        assert!(within(linked).unwrap().contains("can't read"));
        // a linked `.claude` folder holding it
        let folder = tmp.path().join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(piped.join(".claude"), folder.join(".claude")).unwrap();
        assert!(within(folder).unwrap().contains("can't read"));
        // too much to be settings
        let big = tmp.path().join("big");
        std::fs::create_dir_all(big.join(".claude")).unwrap();
        std::fs::write(
            big.join(".claude/settings.json"),
            vec![b' '; SETTINGS_BYTES as usize + 1],
        )
        .unwrap();
        assert!(within(big).unwrap().contains("can't read"));
        // none at all is still none
        assert!(within(tmp.path().to_path_buf()).is_none());
    }

    /// …NOR ON A MOUNT THAT NEVER ANSWERS: `.claude` can be a mount of its
    /// own (a stalled NFS export, a dead FUSE daemon) while the working
    /// folder answers its probe, and opening it or reading its settings
    /// then never returns. The read runs in a child process given
    /// `SETTINGS_WAIT`: one that never finishes is settings Hearthloom
    /// can't read (the folder counts as widened), told within moments —
    /// and remembered for a while, so asking again leaves no more stuck
    /// children behind.
    #[test]
    fn test_a_folders_settings_read_that_never_answers_is_not_waited_on() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
        std::fs::write(tmp.path().join(".claude/settings.json"), "{}").unwrap();
        assert_eq!(folder_settings(tmp.path()), Ok(Some("{}".to_string())));
        // the read stalls, as it would on such a mount
        settings_read_for_test(Some("exec sleep 60"));
        let started = std::time::Instant::now();
        let read = folder_settings(tmp.path());
        let waited = started.elapsed();
        settings_read_for_test(None);
        assert_eq!(read, Err(()));
        assert!(
            waited < SETTINGS_WAIT + std::time::Duration::from_secs(5),
            "waited {waited:?}"
        );
        // remembered: no new read is started for it for now
        let again = std::time::Instant::now();
        assert!(folder_widens(tmp.path()).unwrap().contains("can't read"));
        assert!(again.elapsed() < std::time::Duration::from_secs(1));
    }

    /// A WRITE TOOL'S PATH IS WALKED IN A CHILD PROCESS: `dead/../x.txt`
    /// passes through `dead` before the `..`, and on a mount that stopped
    /// answering that walk never returns. Walked for real it lands beside
    /// `dead`; a walk that never finishes (as there) is a landing that
    /// can't be told — the write is refused — told within moments, and
    /// remembered for a while, so asking again starts no more walks.
    #[test]
    fn test_a_write_paths_walk_that_never_answers_is_not_waited_on() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(work.join("dead")).unwrap();
        let real_work = work.canonicalize().unwrap();
        let runs = tmp.path().join("home/agents/scratch");
        assert_eq!(
            written_at("dead/../x.txt", Some(&work)),
            Some(real_work.join("x.txt"))
        );
        let through = work.join("dead/../y.txt").display().to_string();
        // the walk stalls, as it would on such a mount
        walk_for_test(Some("exec sleep 60"));
        let started = std::time::Instant::now();
        let landed = written_at(&through, None);
        let waited = started.elapsed();
        walk_for_test(None);
        assert_eq!(landed, None);
        assert!(!clear_of_other_runs(
            landed.as_deref(),
            root_at(&runs).as_deref(),
            None
        ));
        assert!(
            waited < WALK_WAIT + std::time::Duration::from_secs(5),
            "waited {waited:?}"
        );
        // remembered: no new walk is started for it for now
        let again = std::time::Instant::now();
        assert_eq!(written_at(&through, None), None);
        assert!(again.elapsed() < std::time::Duration::from_secs(1));
        // the walk follows links as the system does: `..` after a link is
        // taken where the link leads
        #[cfg(unix)]
        {
            let away = tmp.path().join("away/deep");
            std::fs::create_dir_all(&away).unwrap();
            std::os::unix::fs::symlink(&away, work.join("to-away")).unwrap();
            assert_eq!(
                written_at("to-away/../z.txt", Some(&work)),
                Some(tmp.path().canonicalize().unwrap().join("away/z.txt"))
            );
            std::os::unix::fs::symlink(tmp.path().join("nowhere"), work.join("gone")).unwrap();
            assert_eq!(written_at("gone/../z.txt", Some(&work)), None);
            assert_eq!(written_at("gone", Some(&work)), None);
        }
    }

    /// A ROOT IS WALKED IN A CHILD PROCESS TOO: the working folder, a write
    /// path or the run folders can be on a mount that stopped answering,
    /// while the path written is somewhere that answers. A root whose walk
    /// never finishes (as there) is one whose landing can't be told: a write
    /// isn't inside it, nor clear of the run folders — told within moments.
    #[test]
    fn test_a_roots_walk_that_never_answers_is_not_waited_on() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        let runs = tmp.path().join("home/agents/scratch");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&runs).unwrap();
        let elsewhere = tmp.path().join("elsewhere/x.txt").display().to_string();
        let written = work.join("x.txt").display().to_string();
        assert!(inside(&written, &work, &work));
        let landed = written_at(&elsewhere, None);
        assert!(clear_of_other_runs(
            landed.as_deref(),
            root_at(&runs).as_deref(),
            None
        ));
        for root in [&work, &runs] {
            walk_stalls_for_test(root);
            let started = std::time::Instant::now();
            let landed = written_at(&written, None);
            assert!(landed.is_some(), "the path written answers");
            let at = root_at(root);
            let held = if root == &work {
                lands_inside(landed.as_deref(), &written, at.as_deref())
            } else {
                clear_of_other_runs(landed.as_deref(), at.as_deref(), None)
            };
            let waited = started.elapsed();
            walk_for_test(None);
            assert_eq!(at, None, "{}", root.display());
            assert!(!held, "{} can't be told", root.display());
            assert!(
                waited < WALK_WAIT + std::time::Duration::from_secs(5),
                "waited {waited:?}"
            );
        }
    }

    /// A CASE ALIAS OF A RUN FOLDER IS THAT FOLDER: on a disk that ignores
    /// case, `agents/SCRATCH/<run>` is `agents/scratch/<run>`, and the walk
    /// names it as the disk does — so a write through it is not clear of the
    /// other runs' folders, and a working folder spelled otherwise still
    /// holds its writes. (A disk that minds case has no such alias.)
    #[test]
    fn test_a_case_alias_of_a_run_folder_is_that_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let runs = tmp.path().join("home/agents/scratch");
        std::fs::create_dir_all(runs.join("t_other")).unwrap();
        let alias = tmp.path().join("home/agents/SCRATCH");
        if !alias.exists() {
            return;
        }
        let write = alias.join("t_other/notes.txt").display().to_string();
        let landed = written_at(&write, None);
        assert!(landed.is_some());
        assert!(!clear_of_other_runs(
            landed.as_deref(),
            root_at(&runs).as_deref(),
            None
        ));
        // its own folder, under either spelling, is its own
        let own = root_at(&runs.join("t_other"));
        assert!(clear_of_other_runs(
            landed.as_deref(),
            root_at(&runs).as_deref(),
            own.as_deref()
        ));
        // a working folder named with another spelling holds what's in it
        let work = tmp.path().join("home/WORK");
        std::fs::create_dir_all(tmp.path().join("home/work")).unwrap();
        let written = tmp.path().join("home/work/a.txt").display().to_string();
        assert!(inside(&written, &work, &work));
        assert!(inside("b.txt", &work, &tmp.path().join("home/work")));
    }
}
