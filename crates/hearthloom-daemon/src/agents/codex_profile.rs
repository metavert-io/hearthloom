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
//!   folders, the folders of installed programs (never the data or the
//!   settings of the services beside them, `PROGRAMS`), the vetted install
//!   (Codex starts its own binary inside the sandbox), git's settings in the
//!   home folder, and the repository of a linked worktree (`keep`);
//! - a folder that would open more than it says is refused before anything
//!   starts (`plan`): the whole disk or a folder right under it, a home
//!   folder or one that holds it, and any that holds, or lies in,
//!   Hearthloom's data, Codex's home (its sign-in) or the install. Every
//!   path of the finished profile is checked once more (`clear_of`);
//! - what git or a coding agent trusts is never written, at any depth, nor
//!   made in the temp folder to be moved in: the names an edit is refused
//!   for too (`NEVER_EDITED`, one list for both). What a commit needs inside
//!   `.git` is listed one by one (`GIT_WRITES`), so a part nobody thought of
//!   stays closed;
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

/// What a commit in a linked worktree writes in the repository it belongs
/// to. The rest of `GIT_WRITES` is in the worktree's own git folder.
const SHARED_GIT_WRITES: [&str; 5] = ["objects", "refs", "logs", "packed-refs", "packed-refs.lock"];

/// The system's and the developer tools' own folders, each listed where it
/// exists (beside Codex's `:minimal`, which alone starts neither `perl` nor
/// Homebrew's `node`).
const SYSTEM_READS: &[&str] = &["/System", "/Library/Developer", "/Applications/Xcode.app"];

/// Where Homebrew and other installers keep programs, and the folders there
/// that hold nothing else. NEVER THE WHOLE: `var` holds the data of the
/// services that run there (databases, logs), `etc` their settings.
const PREFIXES: &[&str] = &["/opt/homebrew", "/usr/local"];
const PROGRAMS: &[&str] = &[
    "bin",
    "sbin",
    "lib",
    "libexec",
    "opt",
    "Cellar",
    "Caskroom",
    "Frameworks",
    "include",
    "share",
    "go",
];
/// Of `etc`, what programs stop without: the certificates and OpenSSL's own
/// settings (Homebrew's `node` doesn't start without them), less the folder
/// for private keys.
const CERTIFICATES: &[&str] = &[
    "ca-certificates",
    "openssl@4",
    "openssl@3",
    "openssl@1.1",
    "openssl",
];
/// And the settings of a git installed there, there or not: git stops at
/// one it is refused, not at one that is missing.
const SYSTEM_GIT_SETTINGS: &[&str] = &["etc/gitconfig", "etc/gitattributes"];

/// git's settings in the home folder (never its stored credentials).
const GIT_SETTINGS: &[&str] = &[".gitconfig", ".config/git/config", IGNORE];
const IGNORE: &str = ".config/git/ignore";

/// What a run is held to.
#[derive(Debug)]
pub struct Plan {
    /// The working folder, links resolved: where Codex is started.
    pub folder: PathBuf,
    /// The permission profile (`permissions.<NAME>`).
    pub profile: Value,
    /// What its commands can't do here that the owner might expect, for the
    /// agent's test.
    pub notes: Vec<String>,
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

/// Which of `names` under `root` are links (`$1` the folder, then the
/// names), and what its `.git` is: one a line, `link <name>`, then
/// `git own` (a folder), `git linked`, its own git folder and the
/// repository's (a worktree `git worktree add` made, whose two pointers name
/// each other), `git elsewhere` (any other file or link), or nothing — as for
/// a folder that isn't there yet, which the run may make.
const LOOK: &str = r#"[ -e "$1" ] || [ -L "$1" ] || exit 0
cd -P -- "$1" || exit 3
shift
for n; do [ -L "$n" ] && printf 'link %s\n' "$n"; done
if [ -d .git ] && [ ! -L .git ]; then echo 'git own'; exit 0; fi
if [ ! -e .git ] && [ ! -L .git ]; then exit 0; fi
at=$PWD/.git
other() { echo 'git elsewhere'; exit 0; }
[ -f .git ] && [ ! -L .git ] || other
line=$(head -c 4096 .git) || other
case $line in 'gitdir: '*) ;; *) other ;; esac
cd -P -- "${line#gitdir: }" 2>/dev/null || other
own=$(pwd -P)
[ -f commondir ] && [ -f gitdir ] || other
back=$(head -c 4096 gitdir) && common=$(head -c 4096 commondir) || other
[ "$back" -ef "$at" ] || other
cd -P -- "$common" 2>/dev/null || other
printf 'git linked\n%s\n%s\n' "$own" "$(pwd -P)""#;

/// A folder's repository, as its `.git` says (`LOOK`).
#[derive(Debug, PartialEq)]
enum Git {
    None,
    Own,
    Linked { own: PathBuf, common: PathBuf },
    Elsewhere,
}

/// `LOOK`'s answer for `root`, in a child process given a few seconds. None
/// when it can't be told.
fn look(root: &Path, names: &[String]) -> Option<(Vec<String>, Git)> {
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", LOOK, "sh"])
        .arg(root)
        .args(names)
        .env_clear()
        .envs(crate::child_env::inherited());
    let out = crate::child_env::run_within(command, None, LOOK_WAIT).ok()?;
    let said = String::from_utf8(out.stdout)
        .ok()
        .filter(|_| out.status.success())?;
    let mut links = Vec::new();
    let mut lines = said.lines();
    while let Some(line) = lines.next() {
        match line {
            "git own" => return Some((links, Git::Own)),
            "git linked" => {
                let rest: Vec<&str> = lines.collect();
                // a name with a line break in it can't be read back
                let [own, common] = rest[..] else {
                    return Some((links, Git::Elsewhere));
                };
                let (own, common) = (PathBuf::from(own), PathBuf::from(common));
                return Some((links, Git::Linked { own, common }));
            }
            "git elsewhere" => return Some((links, Git::Elsewhere)),
            other => links.push(other.strip_prefix("link ")?.to_string()),
        }
    }
    Some((links, Git::None))
}

/// How long one look at a folder may take.
const LOOK_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// A name written so that Codex takes it as a pattern, which only that name
/// matches. A rule by path is a rule for where the path LEADS: for a link,
/// it opens what the link names.
fn as_pattern(name: &str) -> String {
    let (last, _) = name.char_indices().next_back().unwrap_or((0, ' '));
    format!("{}[{}]", &name[..last], &name[last..])
}

/// A writable folder's own rules.
#[derive(Default)]
struct Kept {
    /// Under the folder (`keep`'s `key`).
    own: Map<String, Value>,
    /// By full path: the repository of a linked worktree.
    beside: Map<String, Value>,
    /// What git can't do there, for the agent's test.
    note: Option<String>,
}

/// What `root`'s own rules are: it is written, and nothing of `NEVER_EDITED`
/// in it is, at any depth (nor anything named `.codex…`). `key` names a path
/// under it.
///
/// Its own are read (and a commit's parts of its `.git` written) — BUT ONE
/// THAT IS A LINK, which a repository can carry, is denied by pattern,
/// unread: Codex takes a rule by path for what the link LEADS TO, so it
/// would open that, or hold that and leave the link itself to be replaced.
/// Deeper, each name is denied by pattern, there or not, so none can be
/// made or changed — nor read, which leaves commands no use of a repository
/// inside the folder. Listing those that exist instead would not do: in
/// Codex a pattern wins over a path, so the pattern would have to go, and a
/// new one could then be made anywhere.
///
/// A LINKED WORKTREE's repository is elsewhere: it is read, and only what a
/// commit writes in it, and in the worktree's own git folder there, is
/// written — never its hooks, its settings, another worktree's folder or the
/// pointers between the two. Only when git itself made the two point at each
/// other (a folder can't claim someone else's repository), and the
/// repository is held to what any folder of the run is (`checked`).
fn keep(
    root: &Path,
    key: &dyn Fn(&str) -> String,
    closed: &Closed,
    install: &Install,
) -> Result<Kept> {
    let parts = |git: &str| -> Vec<String> {
        GIT_WRITES
            .iter()
            .flat_map(|part| [format!("{git}{part}"), format!("{git}{part}.lock")])
            .collect()
    };
    let mut names: Vec<String> = NEVER_EDITED.iter().map(|n| n.to_string()).collect();
    names.extend(parts(".git/"));
    let untold = || {
        anyhow!(
            "Hearthloom couldn't look at the folder {}, so the run isn't started",
            root.display()
        )
    };
    let no_links = |at: &Path, links: &[String], parts: &[String]| -> Result<()> {
        match links.iter().find(|l| parts.contains(l)) {
            Some(link) => bail!(
                "{} is a link, which Codex's sandbox can't hold a run to. Remove it, or choose \
                 another folder",
                at.join(link).display()
            ),
            None => Ok(()),
        }
    };
    let (links, git) = look(root, &names).ok_or_else(untold)?;
    let mut kept = Kept::default();
    for name in NEVER_EDITED {
        if links.iter().any(|l| l == name) {
            let pattern = as_pattern(name);
            kept.own
                .insert(key(&format!("{pattern}/**")), json!("deny"));
            kept.own.insert(key(&pattern), json!("deny"));
        } else {
            kept.own.insert(key(name), json!("read"));
        }
    }
    for pattern in [".codex?*", ".codex?*/**"] {
        kept.own.insert(key(pattern), json!("deny"));
    }
    for pattern in never_inside() {
        kept.own.insert(key(&pattern), json!("deny"));
    }
    match git {
        Git::None => {}
        Git::Own => {
            let parts = parts(".git/");
            no_links(root, &links, &parts)?;
            for part in parts {
                kept.own.insert(key(&part), json!("write"));
            }
        }
        Git::Linked { own, common } => {
            let (Some(own), Some(common)) = (root_at(&own), root_at(&common)) else {
                return Err(untold());
            };
            let parts = parts("");
            let apart = !common.starts_with(root) && !root.starts_with(&common);
            let usable = apart
                && own.parent() == Some(common.join("worktrees").as_path())
                // git gives its own folder a plain name, but one renamed to
                // what Codex reads as a pattern would open others
                && [&common, &own].into_iter().all(|at| {
                    checked(at, "the repository", closed, install).is_ok_and(|real| real == *at)
                });
            if !usable {
                kept.note = Some(no_git(root));
                return Ok(kept);
            }
            for (at, written) in [
                (&own, parts.clone()),
                (&common, SHARED_GIT_WRITES.map(String::from).to_vec()),
            ] {
                let (links, _) = look(at, &written).ok_or_else(untold)?;
                no_links(at, &links, &written)?;
                for part in written {
                    let path = at.join(part).display().to_string();
                    kept.beside.insert(path, json!("write"));
                }
            }
            kept.beside
                .insert(common.display().to_string(), json!("read"));
        }
        Git::Elsewhere => kept.note = Some(no_git(root)),
    }
    Ok(kept)
}

/// Patterns for what no command makes or changes in the folders of a folder,
/// however deep.
fn never_inside() -> Vec<String> {
    NEVER_EDITED
        .iter()
        .copied()
        .chain([".codex?*"])
        .flat_map(|name| [format!("*/**/{name}"), format!("*/**/{name}/**")])
        .collect()
}

fn no_git(root: &Path) -> String {
    format!(
        "Git won't work in {}: its .git leads to a repository somewhere else, and Hearthloom opens \
         one only for a worktree that `git worktree add` made and that is still where it was made \
         (not for a submodule).",
        root.display()
    )
}

/// What opening git's settings in the home folder adds to `files`, and what
/// of them stays closed, for the agent's test. A LINKED ONE (kept with other
/// settings files) is opened where it leads, unless that is closed to runs;
/// never written, even where the file lies in a folder the run may write.
fn git_settings(home: &Path, files: &mut Map<String, Value>, closed: &Closed) -> Vec<String> {
    let mut notes = Vec::new();
    for name in GIT_SETTINGS {
        let file = home.join(name);
        let at = match root_at(&file) {
            Some(at) if closed.touched(&at).is_none() => at,
            _ => {
                notes.push(format!(
                    "Commands can't read your git settings in ~/{name}: it is a link that leads \
                     nowhere, or into a folder closed to every run."
                ));
                continue;
            }
        };
        for path in [&file, &at] {
            files.insert(path.display().to_string(), json!("read"));
        }
        if *name != IGNORE && includes_others(&at) {
            notes.push(format!(
                "Your git settings in ~/{name} include other files, which commands can't read \
                 (they often hold tokens). Where one of them applies, git stops with an error."
            ));
        }
    }
    notes
}

/// Does this git settings file include another? Read in a child process.
fn includes_others(file: &Path) -> bool {
    let mut command = std::process::Command::new("/usr/bin/grep");
    command
        .args(["-qi", r"^[[:space:]]*\[[[:space:]]*include", "--"])
        .arg(file)
        .env_clear()
        .envs(crate::child_env::inherited());
    crate::child_env::run_within(command, None, LOOK_WAIT).is_ok_and(|out| out.status.success())
}

/// Why this agent's envelope can't go with its working folder, if it
/// can't, said when either is saved and when a run starts (`plan`): A
/// WRITABLE PATH THAT HOLDS THE WORKING FOLDER. What closes the
/// repositories inside a writable folder would close the working folder's
/// own too. None where either can't be told. Blocking.
pub fn holds_folder(env: &Envelope, folder: &Path) -> Option<String> {
    let folder = root_at(folder)?;
    env.write_paths.iter().find_map(|path| {
        let real = root_at(&super::expand_home(path))?;
        (real != folder && folder.starts_with(&real)).then(|| {
            format!(
                "the writable path {path} holds the working folder, which would shut its own git \
                 repository. The working folder is writable already: take this path out, or name \
                 a folder that doesn't hold it"
            )
        })
    })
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
    for prefix in PREFIXES.iter().map(Path::new).filter(|p| p.is_dir()) {
        for dir in PROGRAMS.iter().map(|d| prefix.join(d)) {
            if dir.is_dir() {
                files.insert(dir.display().to_string(), json!("read"));
            }
        }
        for dir in CERTIFICATES.iter().map(|d| prefix.join("etc").join(d)) {
            if dir.is_dir() {
                files.insert(dir.display().to_string(), json!("read"));
                let keys = dir.join("private").display().to_string();
                files.insert(keys, json!("deny"));
            }
        }
        for file in SYSTEM_GIT_SETTINGS {
            files.insert(prefix.join(file).display().to_string(), json!("read"));
        }
    }
    let mut notes = match home() {
        Some(home) => git_settings(&home, &mut files, &closed),
        None => Vec::new(),
    };
    files.insert(install.dir.display().to_string(), json!("read"));
    files.insert(temp.display().to_string(), json!("write"));
    // one made in the temp folder could be moved into the others, inside a
    // folder whose own name nothing denies
    for pattern in never_inside() {
        files.insert(temp.join(&pattern).display().to_string(), json!("deny"));
        // and right in it
        let own = pattern.trim_start_matches("*/**/");
        files.insert(temp.join(own).display().to_string(), json!("deny"));
    }
    if let Some(why) = holds_folder(env, &folder) {
        bail!("{why}");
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
        let key = |p: &str| real.join(p).display().to_string();
        let kept = keep(&real, &key, &closed, install)?;
        files.extend(kept.own);
        files.extend(kept.beside);
        notes.extend(kept.note);
    }
    let kept = keep(&folder, &|p| p.to_string(), &closed, install)?;
    files.extend(kept.beside);
    files.insert(":workspace_roots".into(), Value::Object(kept.own));
    notes.extend(kept.note);
    clear_of(&files, &closed)?;
    Ok(Plan {
        folder,
        profile: json!({
            "extends": ":workspace",
            "filesystem": files,
            "network": network(env),
        }),
        notes,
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

/// What a home folder's git settings open, and what is said of them.
#[cfg(test)]
pub(crate) fn git_settings_for_test(
    home: &Path,
    data_home: &Path,
    install: &Install,
) -> (Map<String, Value>, Vec<String>) {
    let mut files = Map::new();
    let notes = git_settings(home, &mut files, &Closed::of(data_home, install).unwrap());
    (files, notes)
}
