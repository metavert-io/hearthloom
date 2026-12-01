//! CODEX (OpenAI) THROUGH THE ACP BRIDGE — RUNS ONLY THE VETTED FILES.
//!
//! The harness is `@agentclientprotocol/codex-acp` (a Node script) starting
//! OpenAI's `codex app-server`. Both were vetted at exact versions; a run
//! (and the Agents page's test) uses them only when every file still is
//! what was vetted:
//!
//! - ONE INSTALL FOLDER (`adapter_dir`, by default
//!   `~/.local/lib/hearthloom-codex/current`, which
//!   `scripts/install-codex-acp.sh` points at a read-only, versioned
//!   folder) holding the adapter's `dist/index.js`, the Codex binary and
//!   the wrapper `codex-app-server` — two lines that run that binary with
//!   `--strict-config`, so a settings file Codex can't read stops it
//!   instead of falling back to its defaults;
//! - before each start the script and the binary are hashed (off the
//!   runtime: they are large) and must match `PINS`, and the wrapper's text
//!   must be exactly what the script writes (`wrapper_text`);
//! - Node runs by its ABSOLUTE path (`node_path`, else the usual Homebrew
//!   places): the daemon's PATH is launchd's short one, and the script's
//!   `#!/usr/bin/env node` would find nothing;
//! - Codex's own home (`codex_home`, by default `~/.codex-hearthloom`) must
//!   exist with its `config.toml` — the ONLY place Codex's settings can go,
//!   analytics, plugins and web search off among them — and must hold none
//!   of `HOME_REFUSED`;
//! - its environment is `child_env::inherited()` plus exactly `env`, never a
//!   run's secrets, and none of `FORBIDDEN_ENV` (acp.rs drops them whatever
//!   adds them).
//!
//! On a hosted node an agent's own program paths are ignored
//! (`acp::find_program`'s rule), so Codex isn't available there at all.
//! Updating means vetting the new versions again and changing `PINS` and
//! the install script together — never letting either float.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::AgentRow;

/// The vetted versions and the sha256 of the two files that run.
pub struct Pins {
    pub adapter_version: &'static str,
    /// sha256 of `ADAPTER_SCRIPT`
    pub adapter_sha256: &'static str,
    pub codex_version: &'static str,
    /// sha256 of `CODEX_BINARY`
    pub codex_sha256: &'static str,
    /// The pinned binary is built for Apple silicon Macs only.
    pub apple_silicon_only: bool,
}

/// `@agentclientprotocol/codex-acp@2.12.1` and `@openai/codex@0.172.0`
/// (darwin-arm64), vetted 2026-11-30: provenance, signatures, the bundle
/// against its tagged source, and a read-only audit.
pub const PINS: Pins = Pins {
    adapter_version: "2.12.1",
    adapter_sha256: "df41d2b8fc9d1247c035adcaf73d639c610b579ed84dbe5e6e98f51cc2940827",
    codex_version: "0.172.0",
    codex_sha256: "f30a99714dc984876864239ef60563949b1e21421a7c9180422f51fd39186bc6",
    apple_silicon_only: true,
};

/// The mode a Codex session must report after `session/new` (and is asked
/// for with `INITIAL_AGENT_MODE`): every turn `on-request`, its reviewer the
/// user, a read-only sandbox. An unknown or missing mode would fall back to
/// the adapter's "Auto review", where a model approves in Hearthloom's
/// place — so acp.rs refuses to prompt unless this one is reported.
pub const MODE: &str = "read-only";

/// Inside the install folder.
pub const ADAPTER_SCRIPT: &str = "adapter/package/dist/index.js";
pub const CODEX_BINARY: &str = "codex/package/vendor/aarch64-apple-darwin/bin/codex";
pub const WRAPPER: &str = "codex-app-server";
const DEFAULT_DIR: &str = ".local/lib/hearthloom-codex/current";
const DEFAULT_HOME: &str = ".codex-hearthloom";
/// Where Node is looked for when the agent names none (first that exists).
pub const NODES: &[&str] = &[
    "/opt/homebrew/opt/node@22/bin/node",
    "/opt/homebrew/bin/node",
    "/usr/local/bin/node",
];

/// Entries in Codex's home that refuse a run: its `.env` is loaded into
/// the process (names kept out of the environment could come back that
/// way), `rules/` holds allow rules that skip approval and the sandbox, and
/// `AGENTS.md` is instructions nobody reviewed. The home stays bare.
pub const HOME_REFUSED: &[&str] = &[".env", "rules", "AGENTS.md"];

/// What the adapter must never be handed (acp.rs drops them from the
/// environment whatever adds them): settings or an auth request through
/// the environment, another model provider, a log of its requests, API keys.
pub const FORBIDDEN_ENV: &[&str] = &[
    "CODEX_CONFIG",
    "DEFAULT_AUTH_REQUEST",
    "MODEL_PROVIDER",
    "APP_SERVER_LOGS",
    "CODEX_API_KEY",
    "OPENAI_API_KEY",
];

/// The wrapper the install script writes, word for word: the vetted binary
/// by its absolute path, Codex's own arguments, then `--strict-config`.
pub fn wrapper_text(dir: &Path) -> String {
    format!(
        "#!/bin/sh\nexec {} \"$@\" --strict-config\n",
        dir.join(CODEX_BINARY).display()
    )
}

/// A path the wrapper can name unquoted: letters, digits, `.`, `_`, `-`
/// and `/` only (the install script refuses any other).
fn plain_path(p: &Path) -> bool {
    p.to_str().is_some_and(|s| {
        s.starts_with('/')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
    })
}

/// The sha256 of a file, read in pieces (the binary is ~300 MB).
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Codex can run here at all: on the owner's own machine (a hosted node
/// ignores an agent's program paths), and on the platform the pinned
/// binary is built for. Err says why not, in plain words.
fn available(pins: &Pins) -> Result<()> {
    if !crate::registry_client::unreviewed_install_allowed() {
        bail!(
            "Codex isn't available on a hosted node: it runs only from a vetted install on your own \
             Mac (a hosted node ignores an agent's own program paths)"
        );
    }
    if pins.apple_silicon_only && !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) {
        bail!("the vetted Codex build runs only on Apple silicon Macs");
    }
    Ok(())
}

/// An absolute path the agent names in `key`, if any.
fn named(agent: &AgentRow, key: &str) -> Result<Option<PathBuf>> {
    match agent.config[key]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        None => Ok(None),
        Some(p) if Path::new(p).is_absolute() => Ok(Some(PathBuf::from(p))),
        Some(p) => bail!("{key} must be an absolute path, not {p:?}"),
    }
}

fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("HOME isn't set, so Hearthloom can't find Codex's install"))
}

/// Node: the agent's `node_path`, else the first of `NODES` that exists.
fn node(agent: &AgentRow) -> Result<PathBuf> {
    if let Some(p) = named(agent, "node_path")? {
        if !p.is_file() {
            bail!("node_path {} isn't a program here", p.display());
        }
        return Ok(p);
    }
    NODES
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .ok_or_else(|| {
            anyhow!(
                "Node isn't installed where Hearthloom looks ({}): install node@22 with Homebrew, \
                 or set the agent's node_path",
                NODES.join(", ")
            )
        })
}

/// The install folder and Codex's home as this agent names them (not yet
/// looked at).
fn places(agent: &AgentRow) -> Result<(PathBuf, PathBuf)> {
    let dir = match named(agent, "adapter_dir")? {
        Some(p) => p,
        None => home_dir()?.join(DEFAULT_DIR),
    };
    let home = match named(agent, "codex_home")? {
        Some(p) => p,
        None => home_dir()?.join(DEFAULT_HOME),
    };
    Ok((dir, home))
}

/// One finding about the install, as the Agents page's test shows it.
#[derive(Debug, Clone)]
pub struct Line {
    pub ok: bool,
    pub text: String,
}

fn line(ok: bool, text: impl Into<String>) -> Line {
    Line {
        ok,
        text: text.into(),
    }
}

/// What was found of the install (blocking: it hashes the large files —
/// call it off the runtime). `dir` is the canonical install folder when it
/// could be resolved.
struct Survey {
    dir: Option<PathBuf>,
    adapter_ok: bool,
    lines: Vec<Line>,
}

/// Look at the install folder: both files hashed against `pins`, and the
/// wrapper's text. Each finding is a line; `adapter_ok` only when the
/// script is the vetted one (nothing runs it otherwise, not even
/// `--version`).
fn survey_install(dir: &Path, pins: &Pins) -> Survey {
    let mut lines = Vec::new();
    // a folder on a mount that stopped answering would hold the thread
    if !crate::virtual_source::mount_alive(dir) {
        lines.push(line(
            false,
            format!(
                "the Codex install {} isn't there or doesn't answer — run scripts/install-codex-acp.sh",
                dir.display()
            ),
        ));
        return Survey {
            dir: None,
            adapter_ok: false,
            lines,
        };
    }
    let dir = match std::fs::canonicalize(dir) {
        Ok(d) if d.is_dir() => d,
        _ => {
            lines.push(line(
                false,
                format!(
                    "the Codex install {} isn't there — run scripts/install-codex-acp.sh",
                    dir.display()
                ),
            ));
            return Survey {
                dir: None,
                adapter_ok: false,
                lines,
            };
        }
    };
    if !plain_path(&dir) {
        lines.push(line(
            false,
            format!(
                "the Codex install's path {} has characters the wrapper can't name (only letters, \
                 digits, . _ - and /)",
                dir.display()
            ),
        ));
        return Survey {
            dir: None,
            adapter_ok: false,
            lines,
        };
    }
    let file_line = |what: &str, rel: &str, want: &str, version: &str| -> Line {
        let path = dir.join(rel);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => match sha256_file(&path) {
                Ok(h) if h == want => line(true, format!("{what} {version}: the vetted file")),
                Ok(_) => line(
                    false,
                    format!(
                        "{what}: {} isn't the vetted {version} file — reinstall with \
                         scripts/install-codex-acp.sh",
                        path.display()
                    ),
                ),
                Err(e) => line(
                    false,
                    format!("{what}: couldn't read {} ({e})", path.display()),
                ),
            },
            _ => line(
                false,
                format!(
                    "{what}: {} is missing — run scripts/install-codex-acp.sh",
                    path.display()
                ),
            ),
        }
    };
    let adapter = file_line(
        "the adapter",
        ADAPTER_SCRIPT,
        pins.adapter_sha256,
        pins.adapter_version,
    );
    let adapter_ok = adapter.ok;
    lines.push(adapter);
    lines.push(file_line(
        "Codex",
        CODEX_BINARY,
        pins.codex_sha256,
        pins.codex_version,
    ));
    let wrapper = dir.join(WRAPPER);
    let want = wrapper_text(&dir);
    let wrapper_ok = match std::fs::symlink_metadata(&wrapper) {
        Ok(m) if m.is_file() && m.len() <= 4096 => {
            #[cfg(unix)]
            let runnable = {
                use std::os::unix::fs::PermissionsExt;
                m.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let runnable = true;
            runnable && std::fs::read_to_string(&wrapper).is_ok_and(|t| t == want)
        }
        _ => false,
    };
    lines.push(if wrapper_ok {
        line(
            true,
            "the wrapper: as written by the install (adds --strict-config)",
        )
    } else {
        line(
            false,
            format!(
                "the wrapper {} is missing, not runnable or changed — reinstall with \
                 scripts/install-codex-acp.sh",
                wrapper.display()
            ),
        )
    });
    Survey {
        dir: Some(dir),
        adapter_ok,
        lines,
    }
}

/// The vetted `config.toml` (the install script copies this same file):
/// Codex's own safety settings live only there, so a run needs the live one
/// to hold every one of them (`config_holds`).
pub const VETTED_CONFIG: &str = include_str!("codex-config.toml");

/// Settings the owner may set otherwise, and to what.
const OWNERS_CHOICE: &[(&str, &[&str])] =
    &[("cli_auth_credentials_store", &["\"file\"", "\"keyring\""])];

/// Settings the owner may add (they choose a model, nothing about safety).
const MAY_ADD: &[&str] = &["model", "model_reasoning_effort"];

/// A config file's settings, `section.key` → value as written: the flat
/// TOML the vetted file uses (sections, one-line values, comments). Anything
/// else — arrays of tables, values over several lines, a key twice — can't
/// be checked, and so doesn't pass.
pub fn toml_settings(text: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut section = String::new();
    for (n, raw) in text.lines().enumerate() {
        // a comment starts at a # outside quotes
        let mut quoted = false;
        let mut cut = raw.len();
        for (i, c) in raw.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '#' if !quoted => {
                    cut = i;
                    break;
                }
                _ => {}
            }
        }
        let line = raw[..cut].trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") {
            return Err(format!(
                "line {}: an array of tables, which Hearthloom can't check",
                n + 1
            ));
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("line {} isn't a setting", n + 1))?;
        let value = value.trim();
        if value.starts_with("\"\"\"")
            || value.starts_with("'''")
            || (value.starts_with('[') && !value.ends_with(']'))
            || (value.starts_with('{') && !value.ends_with('}'))
        {
            return Err(format!(
                "line {}: a value over several lines, which Hearthloom can't check",
                n + 1
            ));
        }
        let full = if section.is_empty() {
            key.trim().to_string()
        } else {
            format!("{section}.{}", key.trim())
        };
        if out.insert(full.clone(), value.to_string()).is_some() {
            return Err(format!("{full} is set twice"));
        }
    }
    Ok(out)
}

/// Does Codex's live `config.toml` hold every vetted setting, add nothing
/// but a model choice, and differ only where the owner may choose?
pub fn config_holds(text: &str) -> Result<(), String> {
    let vetted = toml_settings(VETTED_CONFIG).map_err(|e| format!("the vetted file: {e}"))?;
    let live = toml_settings(text)?;
    for (key, want) in &vetted {
        match live.get(key) {
            None => return Err(format!("it doesn't set {key} (the vetted value is {want})")),
            Some(got) if got == want => {}
            Some(got)
                if OWNERS_CHOICE
                    .iter()
                    .any(|(k, ok)| k == key && ok.contains(&got.as_str())) => {}
            Some(got) => {
                return Err(format!(
                    "it sets {key} = {got} (the vetted value is {want})"
                ))
            }
        }
    }
    if let Some(extra) = live
        .keys()
        .find(|k| !vetted.contains_key(*k) && !MAY_ADD.contains(&k.as_str()))
    {
        return Err(format!("it sets {extra}, which Hearthloom didn't vet"));
    }
    Ok(())
}

/// Look at Codex's home: there, with `config.toml`, holding none of
/// `HOME_REFUSED` (each looked for without following a link). Signed in or
/// not is `auth.json` EXISTING — never opened or read.
fn survey_home(home: &Path) -> (Vec<Line>, bool) {
    let mut lines = Vec::new();
    if !crate::virtual_source::mount_alive(home) || !home.is_dir() {
        lines.push(line(
            false,
            format!(
                "Codex's home {} isn't there — run scripts/install-codex-acp.sh",
                home.display()
            ),
        ));
        return (lines, false);
    }
    let config = home.join("config.toml");
    lines.push(
        if std::fs::symlink_metadata(&config).is_ok_and(|m| m.is_file()) {
            use std::io::Read;
            let mut text = String::new();
            let read = std::fs::File::open(&config)
                .and_then(|f| f.take(1024 * 1024).read_to_string(&mut text));
            match read
                .map_err(|e| e.to_string())
                .and_then(|_| config_holds(&text))
            {
                Ok(()) => line(
                    true,
                    format!(
                        "Codex's home: {}, its config.toml holds the vetted settings",
                        home.display()
                    ),
                ),
                Err(why) => line(
                    false,
                    format!(
                        "Codex's config.toml in {} doesn't hold the vetted settings: {why}",
                        home.display()
                    ),
                ),
            }
        } else {
            line(
                false,
                format!(
                    "Codex's home {} has no config.toml: without it Codex runs on its own defaults \
                     (analytics, plugins and web search on) — run scripts/install-codex-acp.sh",
                    home.display()
                ),
            )
        },
    );
    for name in HOME_REFUSED {
        match super::acp::present(&home.join(name)) {
            Some(false) => {}
            Some(true) => lines.push(line(
                false,
                format!(
                    "Codex's home holds {name}, which Codex would load unreviewed — remove {}",
                    home.join(name).display()
                ),
            )),
            None => lines.push(line(
                false,
                format!("couldn't tell whether Codex's home holds {name}"),
            )),
        }
    }
    let signed_in = std::fs::symlink_metadata(home.join("auth.json")).is_ok();
    (lines, signed_in)
}

/// The sign-in line the owner runs in their own terminal.
pub fn sign_in_line(dir: &Path, home: &Path) -> String {
    format!(
        "CODEX_HOME={} {} login --device-auth",
        home.display(),
        dir.join(CODEX_BINARY).display()
    )
}

/// The environment Codex is given on top of `child_env::inherited()`.
pub fn env(dir: &Path, home: &Path) -> Vec<(String, String)> {
    [
        ("CODEX_HOME", home.display().to_string()),
        ("CODEX_PATH", dir.join(WRAPPER).display().to_string()),
        ("INITIAL_AGENT_MODE", MODE.to_string()),
        ("NO_BROWSER", "1".to_string()),
        ("CODEX_ACP_PROMPT_SUGGESTIONS", "false".to_string()),
        (
            "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED",
            "1".to_string(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// What starts a Codex run, once every file is the vetted one and its
/// home is in order: Node by its absolute path, the adapter's script, and
/// Codex's environment. Err in plain words otherwise.
pub async fn start(agent: &AgentRow, pins: &'static Pins) -> Result<super::acp::Start> {
    available(pins)?;
    let node = node(agent)?;
    let (dir, home) = places(agent)?;
    let found = tokio::task::spawn_blocking(move || {
        let install = survey_install(&dir, pins);
        let (home_lines, _signed_in) = survey_home(&home);
        (install, home_lines, home)
    })
    .await
    .map_err(|_| anyhow!("the check of Codex's install didn't finish"))?;
    let (install, home_lines, home) = found;
    if let Some(bad) = install.lines.iter().chain(&home_lines).find(|l| !l.ok) {
        bail!("{}", bad.text);
    }
    let dir = install
        .dir
        .ok_or_else(|| anyhow!("the Codex install couldn't be read"))?;
    Ok(super::acp::Start {
        program: node,
        args: vec![dir.join(ADAPTER_SCRIPT).display().to_string()],
        env: env(&dir, &home),
    })
}

/// The Agents page's test of Codex: each finding as a plain line, the
/// adapter's own `--version` (run only when its script is the vetted one),
/// and whether it is signed in. (ok, the adapter's version, the lines)
pub async fn check(agent: &AgentRow, pins: &'static Pins) -> (bool, Option<String>, Vec<Line>) {
    if let Err(e) = available(pins) {
        return (false, None, vec![line(false, e.to_string())]);
    }
    let mut lines = Vec::new();
    let node = match node(agent) {
        Ok(p) => {
            lines.push(line(true, format!("Node: {}", p.display())));
            Some(p)
        }
        Err(e) => {
            lines.push(line(false, e.to_string()));
            None
        }
    };
    let (dir, home) = match places(agent) {
        Ok(p) => p,
        Err(e) => {
            lines.push(line(false, e.to_string()));
            return (false, None, lines);
        }
    };
    let want = format!("@agentclientprotocol/codex-acp {}", pins.adapter_version);
    let node_found = node.is_some();
    let found = tokio::task::spawn_blocking(move || {
        let install = survey_install(&dir, pins);
        let mut version = None;
        if let (Some(node), Some(dir), true) = (&node, &install.dir, install.adapter_ok) {
            let mut command = std::process::Command::new(node);
            command
                .arg(dir.join(ADAPTER_SCRIPT))
                .arg("--version")
                .current_dir(dir)
                .env_clear()
                .envs(crate::child_env::inherited());
            version =
                crate::child_env::run_within(command, None, std::time::Duration::from_secs(15))
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .chars()
                            .take(200)
                            .collect::<String>()
                            .trim()
                            .to_string()
                    });
        }
        let (home_lines, signed_in) = survey_home(&home);
        (install, version, home_lines, signed_in, home)
    })
    .await;
    let Ok((install, version, home_lines, signed_in, home)) = found else {
        lines.push(line(false, "the check of Codex's install didn't finish"));
        return (false, None, lines);
    };
    lines.extend(install.lines);
    if install.adapter_ok {
        lines.push(match &version {
            Some(v) if *v == want => line(true, format!("the adapter says: {v}")),
            Some(v) => line(false, format!("the adapter says {v:?}, not {want:?}")),
            None if node_found => line(false, "the adapter didn't answer --version"),
            None => line(
                false,
                "the adapter's --version wasn't run: Node wasn't found",
            ),
        });
    }
    let home_ok = home_lines.iter().all(|l| l.ok);
    lines.extend(home_lines);
    if home_ok {
        lines.push(if signed_in {
            line(true, "signed in to Codex")
        } else {
            line(
                false,
                match &install.dir {
                    Some(dir) => format!(
                        "not signed in to Codex yet — run this in your own terminal: {}",
                        sign_in_line(dir, &home)
                    ),
                    None => "not signed in to Codex yet".to_string(),
                },
            )
        });
    }
    let ok = lines.iter().all(|l| l.ok);
    (ok, version.filter(|v| *v == want), lines)
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn test_only_the_vetted_config_passes() {
        assert_eq!(config_holds(VETTED_CONFIG), Ok(()));
        // the owner may keep the sign-in in the keychain, and pick a model
        let keyring = VETTED_CONFIG.replace(
            "cli_auth_credentials_store = \"file\"",
            "cli_auth_credentials_store = \"keyring\"",
        );
        assert_eq!(config_holds(&keyring), Ok(()));
        assert_eq!(
            config_holds(&format!("model = \"gpt-x\"\n{VETTED_CONFIG}")),
            Ok(())
        );
        // a weaker sandbox, a missing switch, an added server: refused
        let weaker = VETTED_CONFIG.replace(
            "sandbox_mode = \"read-only\"",
            "sandbox_mode = \"danger-full-access\"",
        );
        assert!(config_holds(&weaker).unwrap_err().contains("sandbox_mode"));
        let missing = VETTED_CONFIG.replace("request_permissions_tool = false\n", "");
        assert!(config_holds(&missing)
            .unwrap_err()
            .contains("request_permissions_tool"));
        let added = format!("{VETTED_CONFIG}\n[mcp_servers.x]\ncommand = \"x\"\n");
        assert!(config_holds(&added)
            .unwrap_err()
            .contains("mcp_servers.x.command"));
        // what can't be read can't pass; a key twice can't either
        assert!(config_holds(&format!("{VETTED_CONFIG}\nnotify = [\n\"a\"\n]\n")).is_err());
        assert!(config_holds(&format!("web_search = \"live\"\n{VETTED_CONFIG}")).is_err());
    }
}
