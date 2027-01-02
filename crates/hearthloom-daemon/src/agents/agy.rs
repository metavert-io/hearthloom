//! ANTIGRAVITY (Google): THE VETTED PROGRAM IT RUNS FROM. (How a run is
//! spoken to and held is agy_app.rs; its settings and sandbox rules,
//! agy_profile.rs.)
//!
//! - ONE INSTALL FOLDER (`agy_dir`, by default
//!   `~/.local/lib/hearthloom-agy/current`, which `scripts/install-agy.sh`
//!   points at a read-only, versioned folder) holding one file, `agy`.
//!   The owner's own `agy` is never run and never changed: it updates
//!   itself, and this one must not;
//! - before each start the folder and the file must be read-only, the file's
//!   sha256 the pinned one, and its signature whole and Google's
//!   (`codesign`, in a child process);
//! - its updater is turned off (`AGY_CLI_DISABLE_AUTO_UPDATE`), and couldn't
//!   write in that folder anyway;
//! - IT SIGNS IN WITH THE OWNER'S OWN SIGN-IN, which Antigravity keeps in the
//!   login keychain: it gets the real `HOME` for that, and a settings folder
//!   of the run's own (`--gemini-dir`). Hearthloom never looks into
//!   `~/.gemini`.
//!
//! On a hosted node an agent's own program paths are ignored, so Antigravity
//! isn't available there. Updating means vetting the new version and changing
//! `PINS` and the install script together.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use hearthloom_core::store::AgentRow;

use super::codex::{line, Line};

/// The vetted version, and what its file must be.
pub struct Pins {
    pub version: &'static str,
    /// sha256 of `PROGRAM`
    pub sha256: &'static str,
    /// Who must have signed it. None only for a test's stand-in.
    pub team: Option<&'static str>,
    pub apple_silicon_only: bool,
}

/// Antigravity CLI 1.6.7 (darwin-arm64), vetted 2026-12-31: Google's own
/// download, its signature, and how it holds a run.
pub const PINS: Pins = Pins {
    version: "1.6.7",
    sha256: "dc6d00ab3927a299eb2acaab8495966a5546b2b03301f11f4ef174e44ce16aa5",
    team: Some("EQHXZ8M8AV"),
    apple_silicon_only: true,
};

/// What an agent's Antigravity must match: `PINS`, always. (Tests: a
/// stand-in's own.)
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
pub const PROGRAM: &str = "agy";
const DEFAULT_DIR: &str = ".local/lib/hearthloom-agy/current";
const SCRIPT: &str = "scripts/install-agy.sh";

/// What Antigravity is never handed, whatever adds it: a key that would be
/// billed instead of the owner's plan, another place to send what it reads,
/// settings through the environment. Names that begin with one of
/// `FORBIDDEN_PREFIXES` are refused as a run secret's name too
/// (`agy_profile::plan`).
pub const FORBIDDEN_PREFIXES: &[&str] =
    &["GEMINI_", "GOOGLE_", "AGY_", "ANTIGRAVITY_", "CLOUDSDK_"];

/// The install folder as this agent names it (not yet looked at).
pub fn place(agent: &AgentRow) -> Result<PathBuf> {
    Ok(match super::codex::named(agent, "agy_dir")? {
        Some(p) => p,
        None => super::codex::home_dir()?.join(DEFAULT_DIR),
    })
}

/// The folder no run may change (as `codex::own_folders`).
pub fn own_folders(agent: &AgentRow) -> Vec<PathBuf> {
    place(agent).into_iter().collect()
}

/// Whether Antigravity, and so its sandbox, can run on this machine.
pub fn support() -> super::envelope::Support {
    let here = super::codex::vetted_here("Antigravity", PINS.apple_silicon_only);
    super::envelope::Support {
        sandbox: here.is_ok(),
        why: here.err().map(|e| e.to_string()),
    }
}

/// An install that may be run.
#[derive(Debug, Clone)]
pub struct Install {
    /// Links resolved.
    pub dir: PathBuf,
}

impl Install {
    /// What starts `agy acp` with its settings in `gemini`.
    pub fn start(&self, gemini: &Path, env: Vec<(String, String)>) -> super::stdio::Start {
        let mut all = env;
        all.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));
        super::stdio::Start {
            program: self.dir.join(PROGRAM),
            args: vec![
                "acp".into(),
                "--gemini-dir".into(),
                gemini.display().to_string(),
                "--disable-telemetry".into(),
                "--sandbox".into(),
                "--agent".into(),
                super::agy_profile::AGENT.into(),
            ],
            env: all,
        }
    }
}

/// Can nobody write it, its owner included?
fn read_only(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o222 == 0
    }
    #[cfg(not(unix))]
    meta.permissions().readonly()
}

/// The team that signed a program whose signature is whole, asked of
/// `codesign` in child processes.
fn signed_by(program: &Path) -> Option<String> {
    let ask = |args: &[&str]| {
        let mut command = std::process::Command::new("/usr/bin/codesign");
        command
            .args(args)
            .arg(program)
            .env_clear()
            .envs(crate::child_env::inherited());
        let wait = std::time::Duration::from_secs(60);
        crate::child_env::run_within(command, None, wait)
            .ok()
            .filter(|out| out.status.success())
    };
    ask(&["--verify", "--strict"])?;
    let said = ask(&["-dv", "--verbose=2"])?;
    String::from_utf8_lossy(&said.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier=").map(String::from))
}

/// Look at the install (blocking: the program is ~300 MB).
fn look_at(dir: &Path, pins: &Pins) -> std::result::Result<(Install, Line), Line> {
    let bad = |why: String| line(false, format!("{why} — run {SCRIPT}"));
    // a folder on a mount that stopped answering would hold the thread
    let real = crate::virtual_source::mount_alive(dir)
        .then(|| std::fs::canonicalize(dir).ok())
        .flatten()
        .filter(|d| d.is_dir());
    let Some(dir) = real else {
        return Err(bad(format!(
            "the vetted Antigravity {} isn't there or doesn't answer",
            dir.display()
        )));
    };
    let program = dir.join(PROGRAM);
    let Some(file) = std::fs::symlink_metadata(&program)
        .ok()
        .filter(|m| m.is_file())
    else {
        return Err(bad(format!(
            "Antigravity: {} is missing",
            program.display()
        )));
    };
    let folder_kept = std::fs::metadata(&dir).is_ok_and(|m| read_only(&m));
    if !folder_kept || !read_only(&file) {
        return Err(bad(format!(
            "Antigravity: {} can be changed, and a vetted program must be read-only",
            program.display()
        )));
    }
    match super::codex::sha256_file(&program) {
        Ok(hash) if hash == pins.sha256 => {}
        Ok(_) => {
            return Err(bad(format!(
                "Antigravity: {} isn't the vetted {} program",
                program.display(),
                pins.version
            )))
        }
        Err(e) => {
            return Err(line(
                false,
                format!("Antigravity: couldn't read {} ({e})", program.display()),
            ))
        }
    }
    if let Some(team) = pins.team {
        if signed_by(&program).as_deref() != Some(team) {
            return Err(bad(format!(
                "Antigravity: {} isn't signed by Google ({team}), or its signature is broken",
                program.display()
            )));
        }
    }
    let good = line(
        true,
        format!("Antigravity {}: the vetted program", pins.version),
    );
    Ok((Install { dir }, good))
}

/// The install, looked at whole, and the finding as a plain line.
pub async fn survey(agent: &AgentRow, pins: &'static Pins) -> (Line, Option<Install>) {
    let here = super::codex::vetted_here("Antigravity", pins.apple_silicon_only)
        .and_then(|_| place(agent));
    let dir = match here {
        Ok(dir) => dir,
        Err(e) => return (line(false, e.to_string()), None),
    };
    match tokio::task::spawn_blocking(move || look_at(&dir, pins)).await {
        Ok(Ok((install, good))) => (good, Some(install)),
        Ok(Err(bad)) => (bad, None),
        Err(_) => (
            line(false, "the check of the Antigravity install didn't finish"),
            None,
        ),
    }
}

/// The install a run may start from. Err in plain words otherwise.
pub async fn ready(agent: &AgentRow, pins: &'static Pins) -> Result<Install> {
    let (found, install) = survey(agent, pins).await;
    install.ok_or_else(|| anyhow!("{}", found.text))
}
