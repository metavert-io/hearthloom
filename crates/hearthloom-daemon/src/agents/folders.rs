//! WHICH FOLDERS A RUN IN ITS HARNESS'S OWN SANDBOX MAY HAVE, for every
//! harness that has one (Codex, codex_profile.rs; Antigravity,
//! agy_profile.rs): a folder that would open more than it says is refused
//! before anything starts — the whole disk or a folder right under it, a
//! home folder or one that holds it, and any that holds, or lies in,
//! Hearthloom's data, the harness's own home or the files it runs from. And
//! what a folder's `.git` is, which of its entries are links (`look`), and
//! where a link leads that git or a coding agent follows (`leads_to`).
//!
//! Everything here looks at the disk in child processes: call it off the
//! runtime.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};

use super::envelope::{root_at, walked, Envelope, Walked, NEVER_EDITED};

/// Folders a run may never read or write, and the one its harness runs from.
pub struct Closed {
    /// What the harness is called in a refusal.
    label: &'static str,
    folders: Vec<(PathBuf, &'static str)>,
    runs_from: PathBuf,
}

impl Closed {
    /// Each folder as written and where it lands, with what it is.
    pub fn new(
        label: &'static str,
        folders: &[(&Path, &'static str)],
        runs_from: &Path,
    ) -> Result<Closed> {
        let mut all = Vec::new();
        for (path, what) in folders {
            let real = root_at(path)
                .ok_or_else(|| anyhow!("Hearthloom can't tell where {} is", path.display()))?;
            all.push((path.to_path_buf(), *what));
            all.push((real, *what));
        }
        Ok(Closed {
            label,
            folders: all,
            runs_from: runs_from.to_path_buf(),
        })
    }

    /// What `path` holds or lies in, if anything.
    pub fn touched(&self, path: &Path) -> Option<&'static str> {
        self.folders
            .iter()
            .find(|(closed, _)| path.starts_with(closed) || closed.starts_with(path))
            .map(|(_, what)| *what)
    }
}

pub fn home() -> Option<PathBuf> {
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
pub fn checked(path: &Path, what: &str, closed: &Closed) -> Result<PathBuf> {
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
        if p.starts_with(&closed.runs_from) || closed.runs_from.starts_with(p) {
            bail!(
                "{what} {} holds, or lies in, the files {} itself runs from. Choose another \
                 folder",
                path.display(),
                closed.label
            );
        }
    }
    // the harness would read these as patterns
    if real
        .to_str()
        .is_none_or(|p| p.contains(['*', '?', '[', ']']))
    {
        bail!(
            "{what} {} has *, ? or [ in its path, which {}'s sandbox reads as a pattern. Choose \
             another folder",
            path.display(),
            closed.label
        );
    }
    Ok(real)
}

/// Why this agent's envelope can't go with its working folder, if it
/// can't, said when either is saved and when a run starts: A WRITABLE PATH
/// THAT HOLDS THE WORKING FOLDER. What closes the repositories inside a
/// writable folder would close the working folder's own too. None where
/// either can't be told. Blocking.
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
pub enum Git {
    None,
    Own,
    Linked { own: PathBuf, common: PathBuf },
    Elsewhere,
}

/// `LOOK`'s answer for `root`, in a child process given a few seconds. None
/// when it can't be told.
pub fn look(root: &Path, names: &[String]) -> Option<(Vec<String>, Git)> {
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

/// Inside a `.git`: what runs commands, or says where git finds them. No run
/// writes them. (A rebase's own folder holds a list of commands.)
pub const GIT_KEPT: &[&str] = &[
    "hooks",
    "config",
    "config.worktree",
    "modules",
    "info",
    "worktrees",
    "commondir",
    "gitdir",
    "rebase-merge",
    "rebase-apply",
];

/// Where a path leads, there or not: of a link to nothing, what it names,
/// which a run could make. None when it can't be told (links in a ring, a
/// folder that doesn't answer).
pub fn leads_to(path: &Path) -> Option<PathBuf> {
    let mut at = path.to_path_buf();
    for _ in 0..8 {
        match walked(at.clone()) {
            Walked::At(real) => return Some(real),
            Walked::Stalled => return None,
            Walked::Untold => {}
        }
        at = at.parent()?.join(link_names(&at)?);
    }
    None
}

/// What a link names, as written in it.
fn link_names(link: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut command = std::process::Command::new("/usr/bin/readlink");
    command
        .args(["-n", "--"])
        .arg(link)
        .env_clear()
        .envs(crate::child_env::inherited());
    let out = crate::child_env::run_within(command, None, LOOK_WAIT)
        .ok()
        .filter(|out| out.status.success() && !out.stdout.is_empty())?;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out.stdout)))
}

/// Where a link leads that lies in `root` under a name no run may change:
/// kept from it as the link is, since what it leads to can be a plain file of
/// the folder. Refused when that holds the folder itself.
pub fn link_leads_to(link: &Path, root: &Path) -> Result<PathBuf> {
    let Some(real) = leads_to(link) else {
        bail!(
            "Hearthloom can't tell where the link {} leads, so what it leads to can't be kept from \
             a run. Remove it, or choose another folder",
            link.display()
        );
    };
    if root.starts_with(&real) {
        bail!(
            "{} is a link to a folder that holds it, so it can't be kept from a run. Remove it, or \
             choose another folder",
            link.display()
        );
    }
    Ok(real)
}

/// Which of the coding agents' own folders in the owner's home really lie
/// inside one of `roots`, by a link (settings kept together under git, say):
/// where each is. A run that may write in that root could change them. One
/// that can't be followed is left out: it leads nowhere a run writes.
pub fn agents_kept_in(home: &Path, roots: &[&Path]) -> Vec<PathBuf> {
    NEVER_EDITED
        .iter()
        .filter(|name| **name != ".git")
        .filter_map(|name| leads_to(&home.join(name)))
        .filter(|at| {
            roots
                .iter()
                .any(|root| at.starts_with(root) && at.as_path() != *root)
        })
        .collect()
}

/// How long one look at a folder may take. (Longer in the tests, as
/// `child_env::LOOK_WAIT` is.)
pub const LOOK_WAIT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 10 } else { 3 });
