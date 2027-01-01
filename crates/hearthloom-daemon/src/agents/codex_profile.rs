//! A RUN'S ENVELOPE AS CODEX'S OWN PERMISSION PROFILE: what its commands may
//! read, write and reach, held by Codex's sandbox (macOS Seatbelt) for the
//! command and everything it starts. Handed over when a run opens its thread
//! (codex_app.rs); nothing is written to Codex's config.
//!
//! - EVERYTHING IS DENIED FIRST (`:root = deny`), always. Codex lets a model
//!   ask for a command to run outside the sandbox, and its request doesn't
//!   say so; with the whole disk denied, a command approved that way gets
//!   nothing more. So no profile without it is ever made;
//! - what may be read is LISTED: the working folder, the envelope's write
//!   paths, the run's own temp folder, the system's and the developer tools'
//!   folders, the vetted install (Codex starts its own binary inside the
//!   sandbox) and git's settings in the home folder;
//! - a folder that would open more than it says is refused before anything
//!   starts (`plan`): the whole disk or a folder right under it, a home
//!   folder or one that holds it, and any that holds, or lies in,
//!   Hearthloom's data, Codex's home (its sign-in) or the install. Every
//!   path of the finished profile is checked once more (`clear_of`);
//! - what git or a coding agent trusts is never written (`KEPT`), at any
//!   depth, nor made in the temp folder to be moved in: git's hooks and
//!   settings, `.codex`, `.claude`, `.agents`. What a
//!   commit needs inside `.git` is listed one by one (`GIT_WRITES`), so a
//!   part nobody thought of stays closed;
//! - the network is off, or goes through Codex's own proxy, which holds the
//!   envelope's hosts and keeps this machine and the local network out of
//!   reach (`features.network_proxy`, without which the hosts aren't held).
//!
//! An APPROVED change of files is not held by any of this: Codex writes it
//! itself, outside the sandbox, so Hearthloom judges its paths
//! (`envelope::judge_edit`).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};

use super::codex::Install;
use super::envelope::{root_at, Envelope, Network, NEVER_EDITED};

/// The profile's name: what a thread must report it runs under.
pub const NAME: &str = "hearthloom";

/// Folders no command writes, wherever they are.
const KEPT: &[&str] = &[".git", ".codex", ".claude", ".agents"];

/// What a commit, a branch or a merge writes inside `.git`, and nothing
/// else: not `hooks`, `config`, `config.worktree`, `modules`, `info` or a
/// rebase's own folder (its list of commands is run).
const GIT_WRITES: &[&str] = &[
    "objects",
    "refs",
    "logs",
    "HEAD",
    "index",
    "packed-refs",
    "COMMIT_EDITMSG",
    "ORIG_HEAD",
    "FETCH_HEAD",
    "AUTO_MERGE",
    "MERGE_HEAD",
    "MERGE_MSG",
    "MERGE_MODE",
    "SQUASH_MSG",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
];

/// The system's and the developer tools' own folders, each listed where it
/// exists (beside Codex's `:minimal`, which alone starts neither `perl` nor
/// Homebrew's `node`).
const SYSTEM_READS: &[&str] = &[
    "/System",
    "/Library/Developer",
    "/Applications/Xcode.app",
    "/opt/homebrew",
    "/usr/local",
];

/// git's settings in the home folder (never its stored credentials).
const GIT_SETTINGS: &[&str] = &[".gitconfig", ".config/git/config", ".config/git/ignore"];

/// What a run is held to.
#[derive(Debug)]
pub struct Plan {
    /// The working folder, links resolved: where Codex is started.
    pub folder: PathBuf,
    /// The permission profile (`permissions.<NAME>`).
    pub profile: Value,
}

/// Folders a run may never read or write.
struct Closed(Vec<(PathBuf, &'static str)>);

impl Closed {
    /// As written and where each lands.
    fn of(data_home: &Path, install: &Install) -> Result<Closed> {
        let mut all = Vec::new();
        for (path, what) in [
            (data_home, "Hearthloom's own data"),
            (&install.home, "Codex's own home, which holds its sign-in"),
        ] {
            let real = root_at(path)
                .ok_or_else(|| anyhow!("Hearthloom can't tell where {} is", path.display()))?;
            all.push((path.to_path_buf(), what));
            all.push((real, what));
        }
        Ok(Closed(all))
    }

    /// What `path` holds or lies in, if anything.
    fn touched(&self, path: &Path) -> Option<&'static str> {
        self.0
            .iter()
            .find(|(closed, _)| path.starts_with(closed) || closed.starts_with(path))
            .map(|(_, what)| *what)
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
}

/// Is `path` more than one folder's worth: the disk or one right under it, a
/// whole volume, anyone's home folder, or one that holds the home folder?
fn too_wide(path: &Path) -> bool {
    let depth = path.components().count();
    let homes: Vec<PathBuf> = home()
        .into_iter()
        .flat_map(|h| [root_at(&h), Some(h)])
        .flatten()
        .collect();
    depth <= 2
        || (depth <= 3
            && ["/Volumes", "/Users", "/home"]
                .iter()
                .any(|d| path.starts_with(d)))
        || homes.iter().any(|h| h.starts_with(path))
}

/// A folder the run works in, checked as written and where it lands.
fn checked(path: &Path, what: &str, closed: &Closed, install: &Install) -> Result<PathBuf> {
    let Some(real) = root_at(path) else {
        bail!(
            "{what} {} can't be checked: Hearthloom can't tell where it leads",
            path.display()
        );
    };
    for p in [path, real.as_path()] {
        if too_wide(p) {
            bail!(
                "{what} {} is too wide: a run would read and change everything in it. Choose a \
                 folder inside it",
                path.display()
            );
        }
        if let Some(holds) = closed.touched(p) {
            bail!(
                "{what} {} holds, or lies in, {holds}. Choose another folder",
                path.display()
            );
        }
        if p.starts_with(&install.dir) || install.dir.starts_with(p) {
            bail!(
                "{what} {} holds, or lies in, the files Codex itself runs from. Choose another \
                 folder",
                path.display()
            );
        }
    }
    // Codex would read these as patterns
    if real
        .to_str()
        .is_none_or(|p| p.contains(['*', '?', '[', ']']))
    {
        bail!(
            "{what} {} has *, ? or [ in its path, which Codex's sandbox reads as a pattern. Choose \
             another folder",
            path.display()
        );
    }
    Ok(real)
}

/// What `root`'s own rules are, in `rules`: it is written, and nothing of
/// `KEPT` in it is, at any depth. `key` names a path under it.
///
/// Its own are read (and a commit's parts of its `.git` written). Deeper,
/// each name is denied by pattern, there or not, so none can be made or
/// changed — nor read, which leaves commands no use of a repository inside
/// the folder. Listing those that exist instead would not do: in Codex a
/// pattern wins over a path, so the pattern would have to go, and a new one
/// could then be made anywhere.
fn keep(root: &Path, key: &dyn Fn(&str) -> String, rules: &mut Map<String, Value>) {
    for name in KEPT {
        rules.insert(key(name), json!("read"));
        rules.insert(key(&format!("*/**/{name}")), json!("deny"));
        rules.insert(key(&format!("*/**/{name}/**")), json!("deny"));
    }
    if root.join(".git").is_dir() {
        for part in GIT_WRITES {
            rules.insert(key(&format!(".git/{part}")), json!("write"));
            rules.insert(key(&format!(".git/{part}.lock")), json!("write"));
        }
    }
}

/// The profile for one run, or why it can't start. Blocking (folders are
/// looked at in child processes): call it off the runtime.
///
/// `temp` is the run's own temp folder, made before this.
pub fn plan(
    env: &Envelope,
    folder: &Path,
    data_home: &Path,
    install: &Install,
    temp: &Path,
) -> Result<Plan> {
    let closed = Closed::of(data_home, install)?;
    let folder = checked(folder, "the working folder", &closed, install)?;
    let mut files = Map::new();
    files.insert(":root".into(), json!("deny"));
    files.insert(":minimal".into(), json!("read"));
    files.insert(":tmpdir".into(), json!("deny"));
    files.insert(":slash_tmp".into(), json!("deny"));
    // `:workspace` leaves it writable
    files.insert("/var/tmp".into(), json!("deny"));
    for dir in SYSTEM_READS {
        if Path::new(dir).is_dir() {
            files.insert((*dir).into(), json!("read"));
        }
    }
    if let Some(home) = home() {
        for file in GIT_SETTINGS {
            files.insert(home.join(file).display().to_string(), json!("read"));
        }
    }
    files.insert(install.dir.display().to_string(), json!("read"));
    files.insert(temp.display().to_string(), json!("write"));
    // one made in the temp folder could be moved into the others, inside a
    // folder whose own name nothing denies
    for name in KEPT {
        for pattern in [
            name.to_string(),
            format!("{name}/**"),
            format!("*/**/{name}"),
            format!("*/**/{name}/**"),
        ] {
            files.insert(temp.join(pattern).display().to_string(), json!("deny"));
        }
    }
    for path in &env.write_paths {
        let path = super::expand_home(path);
        let real = checked(&path, "the writable path", &closed, install)?;
        let trusted = real.components().any(|c| {
            let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
            NEVER_EDITED.contains(&name.as_str()) || name.starts_with(".codex")
        });
        if trusted {
            bail!(
                "the writable path {} is one git or a coding agent trusts (.git, .codex, .claude \
                 and the like), which no run changes",
                path.display()
            );
        }
        files.insert(real.display().to_string(), json!("write"));
        keep(&real, &|p| real.join(p).display().to_string(), &mut files);
    }
    let mut own = Map::new();
    keep(&folder, &|p| p.to_string(), &mut own);
    files.insert(":workspace_roots".into(), Value::Object(own));
    clear_of(&files, &closed)?;
    Ok(Plan {
        folder,
        profile: json!({
            "extends": ":workspace",
            "filesystem": files,
            "network": network(env),
        }),
    })
}

fn network(env: &Envelope) -> Value {
    let allow = |hosts: &[String]| -> Map<String, Value> {
        hosts.iter().map(|h| (h.clone(), json!("allow"))).collect()
    };
    match env.network {
        Network::None => json!({"enabled": false}),
        Network::Allowlist => json!({"enabled": true, "domains": allow(&env.hosts)}),
        // through the proxy too: this machine and its network stay closed
        Network::Open => json!({"enabled": true, "domains": {"*": "allow"}}),
    }
}

/// THE LAST LOOK, over every path of the finished profile whatever put it
/// there: the whole disk denied, and nothing opened that is, holds or lies
/// in a closed folder, or that holds the home folder.
fn clear_of(files: &Map<String, Value>, closed: &Closed) -> Result<()> {
    if files.get(":root") != Some(&json!("deny")) {
        bail!("the sandbox for this run doesn't deny the whole disk first, so it isn't started");
    }
    for (path, access) in files {
        if access == "deny" || path.starts_with(':') {
            continue;
        }
        let path = Path::new(path);
        let wide = path.components().count() < 2 || home().is_some_and(|h| h.starts_with(path));
        if wide || closed.touched(path).is_some() {
            bail!(
                "the sandbox for this run would open {}, so it isn't started",
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn clear_of_for_test(
    files: &Map<String, Value>,
    data_home: &Path,
    install: &Install,
) -> Result<()> {
    clear_of(files, &Closed::of(data_home, install)?)
}
