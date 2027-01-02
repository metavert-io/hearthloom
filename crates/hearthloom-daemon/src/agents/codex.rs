//! CODEX (OpenAI): ITS INSTALL, AND THE VETTED FILES IT RUNS FROM. (How a
//! run is spoken to and held is codex_app.rs; its sandbox, codex_profile.rs.)
//!
//! The harness is OpenAI's own `codex app-server`, vetted at an exact
//! version; a run (and the Agents page's test) uses it only when every file
//! still is what was vetted:
//!
//! - ONE INSTALL FOLDER (`adapter_dir`, by default
//!   `~/.local/lib/hearthloom-codex/current`, which
//!   `scripts/install-codex-acp.sh` points at a read-only, versioned
//!   folder) holding the Codex binary and the wrapper `codex-app-server` —
//!   two lines that run that binary with `--strict-config`, so a settings
//!   file Codex can't read stops it instead of falling back to its defaults.
//!   It also holds the ACP adapter Hearthloom used before (0.5.102 to
//!   0.5.112): nothing runs it now, but the install is vetted whole;
//! - before each start the files are hashed (off the runtime: they are
//!   large) and must match `PINS`, and the wrapper's text must be exactly
//!   what the script writes (`wrapper_text`);
//! - Codex's own home (`codex_home`, by default `~/.codex-hearthloom`) must
//!   exist with its `config.toml` — analytics, plugins, hooks and web search
//!   off among its settings — and must hold none of `HOME_REFUSED`. What
//!   differs between runs (the folder, the envelope, the tool servers) is
//!   handed over when a run opens its thread, never written there;
//! - TWO LINES ARE RETIRED (`RETIRED`): `approval_policy` and `sandbox_mode`.
//!   Codex's strict approval policy can't be named in a config any more — it
//!   follows from naming none for a folder marked untrusted — and a
//!   `sandbox_mode` would stand in for the permission profile. An install
//!   from before has both taken out by Hearthloom (`retire_old_lines`),
//!   and only when the rest of the file is the vetted one;
//! - its environment is `child_env::inherited()` plus exactly `env`, never a
//!   run's secrets, and none of `FORBIDDEN_ENV`.
//!
//! On a hosted node an agent's own program paths are ignored
//! (`find_claude`'s rule), so Codex isn't available there at all.
//! Updating means vetting the new version again and changing `PINS` and
//! the install script together — never letting either float.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::AgentRow;

/// The vetted versions and the sha256 of the two large files.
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

/// What an agent's Codex must match: `PINS`, always. (Tests: a stand-in
/// install's own.)
pub fn pins_for(agent: &AgentRow) -> &'static Pins {
    #[cfg(test)]
    if let Some(pins) = stand_ins().lock().unwrap().get(&agent.id) {
        return pins;
    }
    let _ = agent;
    &PINS
}

#[cfg(test)]
pub(crate) fn stand_ins(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, &'static Pins>> {
    static PINNED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, &'static Pins>>,
    > = std::sync::OnceLock::new();
    PINNED.get_or_init(Default::default)
}

/// Inside the install folder.
pub const ADAPTER_SCRIPT: &str = "adapter/package/dist/index.js";
pub const CODEX_BINARY: &str = "codex/package/vendor/aarch64-apple-darwin/bin/codex";
pub const WRAPPER: &str = "codex-app-server";
const DEFAULT_DIR: &str = ".local/lib/hearthloom-codex/current";
const DEFAULT_HOME: &str = ".codex-hearthloom";
/// Entries in Codex's home that refuse a run: its `.env` is loaded into
/// the process (names kept out of the environment could come back that
/// way), `rules/` holds allow rules that skip approval and the sandbox, and
/// `AGENTS.md` is instructions nobody reviewed. The home stays bare.
pub const HOME_REFUSED: &[&str] = &[".env", "rules", "AGENTS.md"];

/// What Codex must never be handed (`stdio::run_env` drops them whatever
/// adds them): settings through the environment, another model provider,
/// API keys that would be billed instead of the owner's plan.
pub const FORBIDDEN_ENV: &[&str] = &[
    "CODEX_CONFIG",
    "MODEL_PROVIDER",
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

/// A vetted harness can run here at all: on the owner's own machine (a
/// hosted node ignores an agent's program paths), and on the platform the
/// pinned binary is built for. Err says why not, in plain words.
pub(super) fn vetted_here(label: &str, apple_silicon_only: bool) -> Result<()> {
    if !crate::registry_client::unreviewed_install_allowed() {
        bail!(
            "{label} isn't available on a hosted node: it runs only from a vetted install on your own \
             Mac (a hosted node ignores an agent's own program paths)"
        );
    }
    if apple_silicon_only && !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) {
        bail!("the vetted {label} build runs only on Apple silicon Macs");
    }
    Ok(())
}

fn available(pins: &Pins) -> Result<()> {
    vetted_here("Codex", pins.apple_silicon_only)
}

/// An absolute path the agent names in `key`, if any.
pub(super) fn named(agent: &AgentRow, key: &str) -> Result<Option<PathBuf>> {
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

pub(super) fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("HOME isn't set, so Hearthloom can't find the vetted install"))
}

/// The install folder and Codex's home as this agent names them (not yet
/// looked at).
pub fn places(agent: &AgentRow) -> Result<(PathBuf, PathBuf)> {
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

/// The folders no run may change or read: the install and Codex's home
/// (`envelope::judge_edit`). None where they can't be named: no Codex starts
/// from there, and a run that did start is held by its own
/// (`OwnFiles::never`).
pub fn own_folders(agent: &AgentRow) -> Vec<PathBuf> {
    places(agent).map_or_else(|_| Vec::new(), |(dir, home)| vec![dir, home])
}

/// Whether Codex, and so its sandbox, can run on this machine.
pub fn support() -> super::envelope::Support {
    let here = available(&PINS);
    super::envelope::Support {
        sandbox: here.is_ok(),
        why: here.err().map(|e| e.to_string()),
    }
}

/// One finding about the install, as the Agents page's test shows it.
#[derive(Debug, Clone)]
pub struct Line {
    pub ok: bool,
    pub text: String,
}

pub fn line(ok: bool, text: impl Into<String>) -> Line {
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
    lines: Vec<Line>,
}

/// Look at the install folder: both files hashed against `pins`, and the
/// wrapper's text. Each finding is a line.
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
        return Survey { dir: None, lines };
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
            return Survey { dir: None, lines };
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
        return Survey { dir: None, lines };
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
    lines.push(file_line(
        "the adapter (not used any more)",
        ADAPTER_SCRIPT,
        pins.adapter_sha256,
        pins.adapter_version,
    ));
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
        lines,
    }
}

/// The vetted `config.toml` (the install script copies this same file):
/// Codex's own safety settings live only there, so a run needs the live one
/// to hold every one of them (`config_holds`).
pub const VETTED_CONFIG: &str = include_str!("codex-config.toml");

/// Settings the vetted file held until 0.5.112, and their values then.
/// Nothing may set them now: what a run is asked about and held to comes
/// from its thread (codex_app.rs).
const RETIRED: &[(&str, &str)] = &[
    ("approval_policy", "\"on-request\""),
    ("sandbox_mode", "\"read-only\""),
];

/// The config without its retired lines, if it holds one. Only whole lines
/// above the first section, each with exactly the value it had: anything
/// else is left for `config_holds` to refuse.
pub fn without_retired(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let (mut top, mut found) = (true, false);
    for raw in text.split_inclusive('\n') {
        let line = raw.trim();
        top &= !line.starts_with('[');
        let setting = top
            .then(|| line.split_once('='))
            .flatten()
            .map(|(k, v)| (k.trim(), v.split('#').next().unwrap_or("").trim()));
        if setting.is_some_and(|s| RETIRED.contains(&s)) {
            found = true;
        } else {
            out.push_str(raw);
        }
    }
    found.then_some(out)
}

/// AN INSTALL FROM BEFORE KEEPS WORKING: take the retired lines out of its
/// `config.toml`, when it is a plain file and what is left is the vetted
/// config. Any other file stays as it is, and the look at the home says
/// what is wrong with it. Written beside it and renamed over it, so Codex
/// never reads half a file.
pub fn retire_old_lines(home: &Path) -> Result<bool> {
    use std::io::{Read, Write};
    let config = home.join("config.toml");
    let Ok(meta) = std::fs::symlink_metadata(&config) else {
        return Ok(false);
    };
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Ok(false);
    }
    let mut text = String::new();
    std::fs::File::open(&config)?
        .take(1024 * 1024)
        .read_to_string(&mut text)?;
    let Some(new) = without_retired(&text).filter(|t| config_holds(t).is_ok()) else {
        return Ok(false);
    };
    let beside = home.join(format!(".config-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&beside).and_then(|mut f| {
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&beside, &config)
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&beside);
        bail!(
            "Codex's config.toml in {} holds two lines Codex no longer takes (approval_policy and \
             sandbox_mode), and Hearthloom couldn't take them out: {e}",
            home.display()
        );
    }
    Ok(true)
}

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

/// Look at Codex's home: there, with `config.toml` (its retired lines taken
/// out first), holding none of `HOME_REFUSED` (each looked for without
/// following a link). Whether it is signed in is asked of Codex itself
/// (codex_app.rs), never read off a file here.
fn survey_home(home: &Path) -> Vec<Line> {
    let mut lines = Vec::new();
    if !crate::virtual_source::mount_alive(home) || !home.is_dir() {
        lines.push(line(
            false,
            format!(
                "Codex's home {} isn't there — run scripts/install-codex-acp.sh",
                home.display()
            ),
        ));
        return lines;
    }
    if let Err(e) = retire_old_lines(home) {
        lines.push(line(false, e.to_string()));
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
        match super::stdio::present(&home.join(name)) {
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
    lines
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
pub fn env(home: &Path) -> Vec<(String, String)> {
    [
        ("CODEX_HOME", home.display().to_string()),
        ("NO_BROWSER", "1".to_string()),
        (
            "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED",
            "1".to_string(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// A Codex install that may be run: every file the vetted one, its home in
/// order.
#[derive(Debug, Clone)]
pub struct Install {
    /// Links resolved.
    pub dir: PathBuf,
    /// Codex's home, as the agent names it.
    pub home: PathBuf,
}

impl Install {
    /// What starts `codex app-server`: the wrapper, by its absolute path.
    pub fn start(&self) -> super::stdio::Start {
        super::stdio::Start {
            program: self.dir.join(WRAPPER),
            args: vec!["app-server".into()],
            env: env(&self.home),
        }
    }
}

/// Look at the whole install: each finding as a plain line, and the install
/// when every one is good.
pub async fn survey(agent: &AgentRow, pins: &'static Pins) -> (Vec<Line>, Option<Install>) {
    let bad = |e: String| (vec![line(false, e)], None);
    if let Err(e) = available(pins) {
        return bad(e.to_string());
    }
    let (dir, home) = match places(agent) {
        Ok(p) => p,
        Err(e) => return bad(e.to_string()),
    };
    let looked = tokio::task::spawn_blocking(move || {
        let install = survey_install(&dir, pins);
        (install, survey_home(&home), home)
    })
    .await;
    let Ok((install, home_lines, home)) = looked else {
        return bad("the check of Codex's install didn't finish".into());
    };
    let mut lines = install.lines;
    lines.extend(home_lines);
    let good = lines.iter().all(|l| l.ok);
    let found = install.dir.filter(|_| good);
    (lines, found.map(|dir| Install { dir, home }))
}

/// The install a run may start from. Err in plain words otherwise.
pub async fn ready(agent: &AgentRow, pins: &'static Pins) -> Result<Install> {
    let (lines, install) = survey(agent, pins).await;
    install.ok_or_else(|| {
        let why = lines.into_iter().find(|l| !l.ok).map(|l| l.text);
        anyhow!(
            "{}",
            why.unwrap_or_else(|| "the Codex install couldn't be read".into())
        )
    })
}

#[cfg(test)]
pub(crate) mod config_tests {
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
        // a weaker setting, a missing switch, an added server: refused
        let weaker = VETTED_CONFIG.replace("inherit = \"core\"", "inherit = \"all\"");
        assert!(config_holds(&weaker)
            .unwrap_err()
            .contains("shell_environment_policy.inherit"));
        let hooks = VETTED_CONFIG.replace("\nhooks = false", "\nhooks = true");
        assert!(config_holds(&hooks).unwrap_err().contains("features.hooks"));
        // nor a sandbox or an approval policy of its own, whatever it says
        for line in [
            "sandbox_mode = \"danger-full-access\"",
            "sandbox_mode = \"read-only\"",
            "approval_policy = \"never\"",
            "approval_policy = \"on-request\"",
            "default_permissions = \":workspace\"",
        ] {
            let key = line.split(' ').next().unwrap();
            assert!(config_holds(&format!("{line}\n{VETTED_CONFIG}"))
                .unwrap_err()
                .contains(key));
        }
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

    /// The vetted file as 0.5.112 installed it.
    pub(crate) fn before() -> String {
        VETTED_CONFIG.replacen(
            "approvals_reviewer = \"user\"\n",
            "approval_policy = \"on-request\"           # \"untrusted\" is refused by Codex 0.172\n\
             approvals_reviewer = \"user\"\nsandbox_mode = \"read-only\"\n",
            1,
        )
    }

    #[test]
    fn test_an_install_from_before_loses_its_two_retired_lines_only() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let old = before();
        assert!(config_holds(&old).is_err());
        // the owner's own choices stay
        let own = format!("model = \"gpt-x\"\n{old}").replace("\"file\" ", "\"keyring\" ");
        std::fs::write(&config, &own).unwrap();
        assert!(retire_old_lines(dir.path()).unwrap());
        let now = std::fs::read_to_string(&config).unwrap();
        assert_eq!(config_holds(&now), Ok(()));
        let lost: Vec<&str> = own.lines().filter(|l| !now.contains(l)).collect();
        assert_eq!(lost.len(), 2, "{lost:?}");
        assert_eq!(now.lines().count() + 2, own.lines().count());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&config).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // once is enough, and nothing is left beside it
        assert!(!retire_old_lines(dir.path()).unwrap());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        // a file that isn't the vetted one otherwise, or sets them to
        // anything else, is left exactly as it is
        for other in [
            old.replace("\"on-request\"", "\"never\""),
            old.replace("\"read-only\"", "\"danger-full-access\""),
            old.replace("\nhooks = false", "\nhooks = true"),
            format!("{old}\n[mcp_servers.x]\ncommand = \"x\"\n"),
            format!("{VETTED_CONFIG}\n[profiles.x]\nsandbox_mode = \"read-only\"\n"),
        ] {
            std::fs::write(&config, &other).unwrap();
            assert!(!retire_old_lines(dir.path()).unwrap());
            assert_eq!(std::fs::read_to_string(&config).unwrap(), other);
            assert!(config_holds(&other).is_err());
        }
        // never through a link
        #[cfg(unix)]
        {
            let real = dir.path().join("elsewhere");
            std::fs::write(&real, &old).unwrap();
            std::fs::remove_file(&config).unwrap();
            std::os::unix::fs::symlink(&real, &config).unwrap();
            assert!(!retire_old_lines(dir.path()).unwrap());
            assert_eq!(std::fs::read_to_string(&real).unwrap(), old);
        }
    }
}
