//! PROCEDURES: STANDING ORDERS THAT TURN INTO CODE (v78). For recurring
//! work the most robust form is code the agent writes and maintains,
//! reviewed like any change, then run on schedule with no model call. An
//! order may name a procedure: an executable file of the git repository in
//! its agent's working folder (a path inside it) plus the commit the owner
//! approved.
//!
//! - WHAT RUNS IS THE APPROVED COMMIT, READ FROM GIT (`export`), never the
//!   files in the working folder: each run fetches that one commit from the
//!   folder's repository into a fresh object store of its own (git hashes
//!   every object it receives, so an object rewritten in the folder's
//!   store under the approved id can't arrive under it — the fetch fails),
//!   with replacement objects and grafts off, then writes the commit's
//!   files, read raw (no filter, attribute or program the folder's settings
//!   name), into a per-run folder and runs the script from there. An edit
//!   in the working folder — by an agent or anyone — changes nothing that
//!   runs; a new commit runs only once the owner approves it, after seeing
//!   what it changes (`review`: content one file at a time;
//!   `diff_summary`: files and line counts for text clients).
//! - ITS ENVELOPE (`plan`): the process starts from an empty environment
//!   plus `child_env::inherited()` and exactly the run secrets the agent's
//!   envelope names, in its per-run folder (`HEARTHLOOM_WORKDIR` names the
//!   working folder, which it may write in), with a temp folder of its own.
//!   Writes and the network are held by the platform sandbox the bridge's
//!   runs use (macOS `sandbox-exec`, Linux `bubblewrap`) where it can hold
//!   a plain process: the sandbox on in the envelope and possible here, and
//!   the network `none` or `open` (an allowlist of hosts needs a proxy only
//!   Claude Code brings). Anything else runs UNENFORCED, said on the order
//!   and the run's card, and is decided as class `other`, which asks by
//!   default (`classes`).
//! - ITS OUTPUT (`run`): stdout is the report (JSON stays structured);
//!   stdout and stderr are bounded, and the values of the secrets it was
//!   given never leave the run. A non-zero exit, a timeout or output that
//!   began as JSON and didn't parse is a FAILURE (`Failure`), and the order
//!   wakes the agent to fix it (`orders.rs`).

use std::io::{BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use hearthloom_core::store::{AgentRow, AgentTaskRow, OrderRow};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::envelope::{Envelope, Network};
// A RUN IS A SESSION OF ITS OWN, and its group is what `kill_group` stops
// (shared with Claude Code's bridge)
use crate::child_env::{kill_group, own_session};
use crate::AppState;

/// The most of a procedure's stdout kept (its report).
pub const STDOUT_MAX: usize = 256 * 1024;
/// The most of its stderr kept (the tail).
pub const STDERR_MAX: usize = 64 * 1024;
/// How long it may run unless its order says otherwise.
pub const DEFAULT_TIMEOUT_SECS: u64 = 300;
const MAX_TIMEOUT_SECS: u64 = 3600;
/// The most files, and bytes, an approved commit may hold (each run
/// writes them all).
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// How long one git command in the agent's folder may take (a fetch of the
/// commit included): the folder can be on a mount that stops answering.
const GIT_WAIT: Duration = Duration::from_secs(120);
/// THE LONGEST A PROCEDURE'S RUN CAN LAST from its start, whatever its
/// order's limit: reading the approved commit (`export`'s four git calls,
/// each given `GIT_WAIT`), the longest time limit an order may set, and
/// reading what it printed after (`DRAIN_GRACE`). The runner's backstop
/// (`expire_overdue`) fails a procedure still marked running only past this
/// (plus its grace) — never by its agent's time limit, which governs agent
/// runs, nor by its order's limit as it is now, which the owner can lower
/// while a run under the longer one goes on.
pub const LONGEST_RUN_SECS: u64 = 4 * GIT_WAIT.as_secs() + MAX_TIMEOUT_SECS + DRAIN_GRACE.as_secs();

/// An order's procedure as stored: the script's path in the agent's
/// working folder, the commit the owner approved (None = not yet), when,
/// and how long one run may take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Procedure {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

impl Procedure {
    /// The order's procedure, if it names one that can be read.
    pub fn of(order: &OrderRow) -> Option<Procedure> {
        serde_json::from_value(order.procedure.clone()?).ok()
    }

    /// The owner's input: a path (and a time limit). A commit is never
    /// taken from here — only `approve` sets one, after the owner saw what
    /// it holds.
    pub fn check(raw: &Value, held: Option<&Procedure>) -> Result<Procedure> {
        let obj = raw
            .as_object()
            .ok_or_else(|| anyhow!("a procedure is {{\"path\": …}}"))?;
        if let Some(other) = obj
            .keys()
            .find(|k| !["path", "timeout_secs"].contains(&k.as_str()))
        {
            return Err(anyhow!(
                "a procedure has no {other:?} (its commit is set by approving it)"
            ));
        }
        let path = check_path(raw["path"].as_str().unwrap_or(""))?;
        let timeout_secs = match raw.get("timeout_secs") {
            None | Some(Value::Null) => held.map_or(DEFAULT_TIMEOUT_SECS, |h| h.timeout_secs),
            Some(v) => v
                .as_u64()
                .filter(|n| (5..=MAX_TIMEOUT_SECS).contains(n))
                .ok_or_else(|| anyhow!("timeout_secs is 5 to {MAX_TIMEOUT_SECS}"))?,
        };
        // the same script keeps its approval; another path needs a new one
        let (commit, approved_at) = match held {
            Some(h) if h.path == path => (h.commit.clone(), h.approved_at.clone()),
            _ => (None, None),
        };
        Ok(Procedure {
            path,
            commit,
            approved_at,
            timeout_secs,
        })
    }
}

/// A script's path inside a working folder: relative, plain parts only,
/// never inside `.git`.
pub fn check_path(raw: &str) -> Result<String> {
    let path = raw.trim().trim_start_matches("./");
    let ok = !path.is_empty()
        && path.len() <= 300
        && !path.starts_with('/')
        && !path.contains(['\\', '\n', '\r', '\0', '"'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && path.split('/').next() != Some(".git");
    if !ok {
        return Err(anyhow!(
            "{raw:?}: give the script's path inside the agent's working folder (like scripts/digest.sh)"
        ));
    }
    Ok(path.to_string())
}

/// A full commit id (git's sha-1 or sha-256 form).
pub fn is_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/* ————— git, read only and without the folder's commands ————— */

/// Run git (in `cwd`), within `wait`, as `confine` sets it up: no program
/// the folder's repository names runs, and no transport at all.
fn git(
    cwd: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    wait: Duration,
) -> Result<std::process::Output> {
    git_over(cwd, args, stdin, wait, "")
}

/// `git`, with only these transports (`GIT_ALLOW_PROTOCOL`, `:`-separated;
/// "" none): only `export`'s fetch of the approved commit reads over one,
/// `file`, from the folder.
fn git_over(
    cwd: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    wait: Duration,
    transports: &str,
) -> Result<std::process::Output> {
    let mut command = std::process::Command::new("git");
    command.env_clear().envs(crate::child_env::inherited());
    confine(&mut command, transports);
    command.args(args).current_dir(cwd);
    crate::child_env::run_within(command, stdin.map(<[u8]>::to_vec), wait)
        .map_err(|e| anyhow!("git {}: {e}", args.first().copied().unwrap_or("")))
}

/// NOTHING THE FOLDER'S REPOSITORY CONFIGURES RUNS: every git started here
/// (unsandboxed, as the daemon's user, in a folder an agent and its
/// procedures write, `.git/config` included) gets, after an empty
/// environment plus what any child may see — the folder's fsmonitor,
/// untracked cache and hooks switched off from the command line (its
/// settings can name a program for each), no pager, no prompt, no
/// credential helper or askpass, no ssh command but one that fails; NO
/// LAZY FETCH (`GIT_NO_LAZY_FETCH`: a promisor remote the folder names
/// would be fetched from for an object its store lacks — one `rev-parse`
/// of a missing commit — running that remote's `uploadpack` or ssh
/// command) and NO TRANSPORT but `transports` (`GIT_ALLOW_PROTOCOL`, which
/// outranks every `protocol.*.allow` the folder sets, for a git that
/// predates the first) — and NO REPLACEMENT OBJECTS AND NO GRAFTS: with
/// `refs/replace` honoured, `git replace <approved> <other>` would make the
/// approved id read as another object. What it sets reaches the git
/// programs it starts, as its environment.
fn confine(command: &mut std::process::Command, transports: &str) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", transports)
        .env("GIT_SSH_COMMAND", "false")
        .env("GIT_ASKPASS", "false")
        .args([
            "--no-replace-objects",
            "-c",
            "core.useReplaceRefs=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.helper=",
            "--no-pager",
        ]);
}

fn git_ok(cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = git(cwd, args, None, GIT_WAIT)?;
    if !out.status.success() {
        return Err(anyhow!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            first_line(&out.stderr)
        ));
    }
    Ok(out.stdout)
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

/// The commit `rev` names in this folder, in full.
pub fn resolve(cwd: &Path, rev: &str) -> Result<String> {
    if rev.starts_with('-') || rev.contains(char::is_whitespace) {
        return Err(anyhow!("{rev:?} isn't a commit"));
    }
    let out = git_ok(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .map_err(|_| anyhow!("{rev:?} isn't a commit in this folder"))?;
    let full = String::from_utf8_lossy(&out).trim().to_string();
    if !is_commit_id(&full) {
        return Err(anyhow!("{rev:?} isn't a commit in this folder"));
    }
    Ok(full)
}

/// The commit the folder's checkout is at, if it has one.
pub fn head(cwd: &Path) -> Option<String> {
    resolve(cwd, "HEAD").ok()
}

/// One entry of a commit's tree.
struct TreeEntry {
    mode: String,
    sha: String,
    size: u64,
    path: String,
}

/// Every entry of a commit's tree (`git_dir`: the repository, or None for
/// the one at `cwd`), with blob sizes.
fn tree(cwd: &Path, git_dir: Option<&Path>, commit: &str) -> Result<Vec<TreeEntry>> {
    let dir_arg = git_dir.map(|d| format!("--git-dir={}", d.display()));
    let mut args: Vec<&str> = dir_arg.iter().map(String::as_str).collect();
    args.extend(["ls-tree", "-r", "-z", "-l", "--full-tree", commit]);
    let out = git_ok(cwd, &args)?;
    let mut entries = Vec::new();
    for item in out.split(|b| *b == 0).filter(|i| !i.is_empty()) {
        let text = String::from_utf8_lossy(item);
        let Some((head, path)) = text.split_once('\t') else {
            continue;
        };
        let mut parts = head.split_whitespace();
        let (Some(mode), Some(_kind), Some(sha), Some(size)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        entries.push(TreeEntry {
            mode: mode.to_string(),
            sha: sha.to_string(),
            size: size.parse().unwrap_or(0),
            path: path.to_string(),
        });
    }
    Ok(entries)
}

/// Does this commit hold the script as an executable file? (What the owner
/// approves must be something that can run.)
pub fn holds_script(cwd: &Path, commit: &str, path: &str) -> Result<()> {
    match tree(cwd, None, commit)?.iter().find(|e| e.path == path) {
        Some(e) if e.mode == "100755" => Ok(()),
        Some(_) => Err(anyhow!(
            "{path} isn't executable in that commit (git add --chmod=+x, then commit)"
        )),
        None => Err(anyhow!("{path} isn't in that commit")),
    }
}

pub fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// What a new commit changes, for the owner's review: each file and its
/// line counts (`-` for a binary file), never a line of content. `from` =
/// the commit approved before (None: everything the commit holds).
pub fn diff_summary(cwd: &Path, from: Option<&str>, to: &str) -> Result<Value> {
    let to = resolve(cwd, to)?;
    let from = match from {
        Some(f) => resolve(cwd, f)?,
        None => {
            // the empty tree, in this repository's hash
            let out = git(
                cwd,
                &["hash-object", "-t", "tree", "--stdin"],
                Some(b""),
                GIT_WAIT,
            )?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };
    let out = git_ok(
        cwd,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-relative",
            &from,
            &to,
        ],
    )?;
    let mut files = Vec::new();
    let (mut added, mut removed) = (0u64, 0u64);
    for item in out.split(|b| *b == 0).filter(|i| !i.is_empty()) {
        let text = String::from_utf8_lossy(item);
        let mut parts = text.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        added += a.parse::<u64>().unwrap_or(0);
        removed += r.parse::<u64>().unwrap_or(0);
        files.push(json!({"path": hearthloom_core::one_line(path), "added": a, "removed": r}));
    }
    let count = files.len();
    files.truncate(200);
    Ok(json!({
        "from": from, "to": to, "files": files, "file_count": count,
        "added": added, "removed": removed, "shown": count.min(200),
    }))
}

const REVIEW_FILE_BYTES: u64 = 200_000;
const REVIEW_DIFF_BYTES: usize = 1_000_000;

/// Review immutable objects, one file per request. Blob sizes are checked
/// before diffing so a large file cannot consume an unbounded diff buffer.
pub fn review(cwd: &Path, from: Option<&str>, to: &str, file: Option<usize>) -> Result<Value> {
    if !is_commit_id(to) || from.is_some_and(|s| !is_commit_id(s)) {
        return Err(anyhow!("review needs the exact commit id"));
    }
    let to = resolve(cwd, to)?;
    // the approved commit can be gone from the folder (history rewritten):
    // then there is nothing to compare with, and everything is shown
    let base = from.and_then(|commit| resolve(cwd, commit).ok());
    let old = match &base {
        Some(commit) => tree(cwd, None, commit)?,
        None => Vec::new(),
    };
    let new = tree(cwd, None, &to)?;
    let before: std::collections::BTreeMap<_, _> = old.iter().map(|e| (&e.path, e)).collect();
    let after: std::collections::BTreeMap<_, _> = new.iter().map(|e| (&e.path, e)).collect();
    if before.len() != old.len() || after.len() != new.len() {
        return Err(anyhow!(
            "filenames cannot be decoded distinctly; the change cannot be reviewed"
        ));
    }
    let paths: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    let changed: Vec<_> = paths
        .into_iter()
        .filter(|path| match (before.get(path), after.get(path)) {
            (Some(a), Some(b)) => a.sha != b.sha || a.mode != b.mode,
            _ => true,
        })
        .collect();
    let unavailable = |path: &String| -> Option<&str> {
        if path.contains('\u{fffd}') {
            return Some("Filename cannot be decoded as UTF-8");
        }
        for e in [before.get(path), after.get(path)].into_iter().flatten() {
            if e.mode == "160000" {
                return Some("Submodule content is not shown");
            }
            if e.size > REVIEW_FILE_BYTES {
                return Some("File exceeds the 200,000 byte review limit");
            }
        }
        None
    };
    let files: Vec<_> = changed
        .iter()
        .enumerate()
        .map(|(i, path)| {
            json!({
                "index": i, "path": hearthloom_core::unseen::reveal(path),
                "unavailable": unavailable(path),
            })
        })
        .collect();
    let mut out = json!({
        "from": from, "to": to, "files": files,
        "from_missing": from.is_some() && base.is_none(),
    });
    let Some(index) = file else {
        return Ok(out);
    };
    let path = changed
        .get(index)
        .ok_or_else(|| anyhow!("no such changed file"))?;
    out["file"] = json!(index);
    if let Some(why) = unavailable(path) {
        out["unavailable"] = json!(why);
        return Ok(out);
    }
    let content = (|| -> Result<String> {
        let mut whole = None;
        for e in [before.get(path), after.get(path)].into_iter().flatten() {
            let blob = git_ok(cwd, &["cat-file", "blob", &e.sha])?;
            if blob.len() as u64 > REVIEW_FILE_BYTES {
                return Err(anyhow!("File exceeds the review limit"));
            }
            if blob.contains(&0) {
                return Err(anyhow!("Binary file: content is not shown"));
            }
            let text = String::from_utf8(blob).map_err(|_| anyhow!("File is not UTF-8 text"))?;
            whole = Some(text);
        }
        let Some(base) = &base else {
            return whole.ok_or_else(|| anyhow!("The file couldn't be read"));
        };
        // from the repository's root, as `tree` names files: the working
        // folder can be below it, and its config can ask for relative paths
        let literal = format!(":(top,literal){path}");
        let bytes = git_ok(
            cwd,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--no-color",
                "--text",
                "--no-relative",
                "--unified=3",
                base,
                &to,
                "--",
                &literal,
            ],
        )?;
        if bytes.len() > REVIEW_DIFF_BYTES {
            return Err(anyhow!("Diff exceeds the 1,000,000 byte review limit"));
        }
        // the two commits differ here, so a blank diff is a failed read
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Err(anyhow!("Git returned no text for this change"));
        }
        String::from_utf8(bytes).map_err(|_| anyhow!("Diff is not UTF-8 text"))
    })();
    if let (None, Some(e)) = (&base, after.get(path)) {
        out["is"] = json!(match (e.mode.as_str(), e.size) {
            ("120000", _) => "link to the path below",
            ("100755", _) => "executable file",
            (_, 0) => "file, empty",
            _ => "file",
        });
    }
    match content {
        Ok(text) => {
            out["text"] = json!(hearthloom_core::unseen::reveal(&text));
        }
        Err(error) => {
            out["unavailable"] = json!(hearthloom_core::unseen::reveal(&error.to_string()));
        }
    }
    Ok(out)
}

/* ————— the approved commit, read from git ————— */

/// The approved commit written out for one run: its files' folder (the
/// process's working folder, read-only) and the script in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Exported {
    pub root: PathBuf,
    pub script: PathBuf,
}

/// THE APPROVED COMMIT, READ FROM GIT, into `scratch` (a folder of this
/// run's own, empty). Its one commit is fetched from the working folder's
/// repository into a fresh object store (`scratch/commit.git`) — every
/// object hashed as it arrives, so one the folder's store holds under the
/// wrong id fails the fetch — with replacement objects and grafts off; its
/// files are then written, read raw (`cat-file --batch`: no filter,
/// attribute or textconv), into `scratch/tree`, with their modes; links
/// only to a file of the commit itself. The files and their folders are
/// READ-ONLY for the run (`seal`) — nothing writes there, the run itself
/// included: it writes in its temp folder and the working folder. Err(why)
/// when it can't be (the commit gone, more than it may hold, a submodule, a
/// link out of it, two of its names one name on this disk, the script not
/// an executable file of it). Sync (runs git); off the runtime; the run's
/// folder goes with `remove_run_dir`.
pub fn export(
    workdir: &Path,
    procedure: &Procedure,
    scratch: &Path,
) -> std::result::Result<Exported, String> {
    let commit = procedure
        .commit
        .as_deref()
        .filter(|c| is_commit_id(c))
        .ok_or("you haven't approved a commit of it yet")?;
    if !crate::virtual_source::mount_alive(workdir) {
        return Err("its working folder doesn't answer".into());
    }
    // its real path: an absolute local path is what git reads as a folder
    let workdir = workdir
        .canonicalize()
        .map_err(|e| format!("its working folder: {e}"))?;
    let failed = |e: anyhow::Error| format!("{e:#}");
    let store = scratch.join("commit.git");
    let format = if commit.len() == 64 { "sha256" } else { "sha1" };
    let init = git(
        scratch,
        &[
            "init",
            "--quiet",
            "--bare",
            &format!("--object-format={format}"),
            &store.display().to_string(),
        ],
        None,
        GIT_WAIT,
    )
    .map_err(failed)?;
    if !init.status.success() {
        return Err(format!(
            "its run's object store: {}",
            first_line(&init.stderr)
        ));
    }
    let git_dir = format!("--git-dir={}", store.display());
    // over `file` alone, from the folder: the git serving it there reads
    // the folder's config, and is started with no transport at all, so a
    // lazy fetch it was led to (a git that ignores `GIT_NO_LAZY_FETCH`)
    // reaches no remote the folder names
    let fetched = git_over(
        scratch,
        &[
            &git_dir,
            "-c",
            "protocol.version=2",
            "-c",
            "uploadpack.allowAnySHA1InWant=true",
            "fetch",
            "--quiet",
            "--no-tags",
            "--depth=1",
            "--upload-pack=GIT_ALLOW_PROTOCOL= git-upload-pack",
            &workdir.display().to_string(),
            commit,
        ],
        None,
        GIT_WAIT,
        "file",
    )
    .map_err(failed)?;
    if !fetched.status.success() {
        return Err(format!(
            "the approved commit {} can't be read from the folder's repository ({})",
            short(commit),
            first_line(&fetched.stderr)
        ));
    }
    let entries = tree(scratch, Some(&store), commit).map_err(failed)?;
    if entries.len() > MAX_FILES {
        return Err(format!("it holds more than {MAX_FILES} files"));
    }
    if entries.iter().map(|e| e.size).sum::<u64>() > MAX_BYTES {
        return Err(format!("it holds more than {} MB", MAX_BYTES >> 20));
    }
    if entries.iter().any(|e| e.mode == "160000") {
        return Err("it has submodules, which can't be read from the commit".into());
    }
    match entries.iter().find(|e| e.path == procedure.path) {
        Some(e) if e.mode == "100755" => {}
        Some(_) => {
            return Err(format!(
                "{} isn't an executable file at the approved commit",
                procedure.path
            ))
        }
        None => return Err(format!("{} isn't in the approved commit", procedure.path)),
    }
    let root = scratch.join("tree");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    for e in &entries {
        if !plain_relative(&e.path) {
            return Err(format!("{:?} isn't a path a commit can hold", e.path));
        }
    }
    // files first (their folders are real folders: no link is made yet),
    // then links — one landing where a folder is fails
    let (links, files): (Vec<&TreeEntry>, Vec<&TreeEntry>) =
        entries.iter().partition(|e| e.mode == "120000");
    let blobs = read_blobs(scratch, &store, &entries).map_err(failed)?;
    // each file as written (the inode its write made), for `holds_only`
    let mut written = std::collections::HashMap::new();
    for e in files {
        let body = blobs.get(&e.sha).ok_or("its files couldn't be read")?;
        let path = root.join(&e.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let inode = write_new(&path, body, e.mode == "100755")
            .map_err(|err| format!("{}: {err}", e.path))?;
        written.insert(e.path.clone(), inode);
    }
    let mut targets = std::collections::HashMap::new();
    for e in &links {
        let target = blobs.get(&e.sha).ok_or("its links couldn't be read")?;
        let target = String::from_utf8(target.clone()).map_err(|_| "a link of it isn't text")?;
        targets.insert(e.path.clone(), target);
    }
    let folders = commit_folders(&entries);
    // each link alone, and then the whole chain it starts — through every
    // other link of the commit — must stay among the commit's own files: a
    // link to its folder's parent (`d/up -> ..`) makes another that reads as
    // inside climb out. Followed in the commit's own entries, never on disk
    // (a link out could lead into a mount that never answers)
    for e in &links {
        let target = &targets[&e.path];
        if !link_stays_inside(&e.path, target)
            || resolve_in_commit(&e.path, &targets, &folders).is_none()
        {
            return Err(format!("{} links out of the commit's own files", e.path));
        }
    }
    for e in &links {
        let target = &targets[&e.path];
        let path = root.join(&e.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // its folder reached through no link: a disk that takes two names
        // as one (a case-insensitive one) would put a link the commit holds
        // at `d/up/x` wherever its link `D/UP` leads
        if !reached_through_no_link(&root, &e.path) {
            return Err(format!("{} links out of the commit's own files", e.path));
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, &path).map_err(|err| format!("{}: {err}", e.path))?;
    }
    // THE APPROVED FILES CAN'T CHANGE DURING THE RUN: written read-only,
    // their folders made so now, then read back — nothing there but what
    // was written. A write tool another run was let make decides on its
    // path as it was then (`envelope::judge`); a link swapped in after that
    // can lead it here, and the system refuses it, whatever path led there
    seal(&root).map_err(|e| format!("its files couldn't be made read-only ({e})"))?;
    let mut seen = 0;
    if !holds_only(&root, "", &folders, &written, &targets, &mut seen)
        || seen != written.len() + targets.len()
    {
        return Err(
            "what was written out isn't the commit's files alone (two of its names may be \
             one name on this disk)"
                .into(),
        );
    }
    let script = root.join(&procedure.path);
    match std::fs::symlink_metadata(&script) {
        Ok(m) if m.file_type().is_file() => Ok(Exported { root, script }),
        _ => Err(format!(
            "{} isn't a plain file of the commit",
            procedure.path
        )),
    }
}

/// A path as git trees hold it: relative, plain parts only.
fn plain_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Does a link at `path` (in the commit) to `target` stay among the
/// commit's own files — relative, never above its top?
fn link_stays_inside(path: &str, target: &str) -> bool {
    if target.is_empty() || target.starts_with('/') || target.contains('\0') {
        return false;
    }
    let mut depth: i64 = path.split('/').count() as i64 - 1;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => depth += 1,
        }
    }
    true
}

/// The most links one path of a commit may pass through (`resolve_in_commit`):
/// more is a loop.
const MAX_LINK_HOPS: usize = 40;

/// Every folder of a commit (each entry's folders, by their exact names).
fn commit_folders(entries: &[TreeEntry]) -> std::collections::HashSet<String> {
    let mut folders = std::collections::HashSet::new();
    for e in entries {
        let mut at = e.path.as_str();
        while let Some((parent, _)) = at.rsplit_once('/') {
            folders.insert(parent.to_string());
            at = parent;
        }
    }
    folders
}

/// Is every folder above `path` (relative to `root`, which is real) a real
/// folder on disk — none of them a link? Reads only the run's own folder.
fn reached_through_no_link(root: &Path, path: &str) -> bool {
    let mut at = root.to_path_buf();
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts.into_iter().all(|part| {
        at.push(part);
        std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_dir())
    })
}

/// Where a path of the commit (relative to its top) leads once every link
/// of the commit it passes through is followed, as a link would be on disk
/// (`links`: each link's path and target; a target is relative to the
/// link's folder) — the parts below the top, or None when it climbs above
/// the top, names an absolute target, follows more than `MAX_LINK_HOPS`
/// links, or goes on through a name that is neither one of the commit's
/// links nor one of its folders (`folders`), by its exact spelling: a disk
/// that takes two spellings as one name (a case-insensitive one: `D/UP`
/// for the link `d/up`) would follow there a link this walk doesn't.
/// Reads nothing on disk.
fn resolve_in_commit(
    path: &str,
    links: &std::collections::HashMap<String, String>,
    folders: &std::collections::HashSet<String>,
) -> Option<Vec<String>> {
    let mut hops = 0;
    let mut at: Vec<String> = Vec::new();
    let mut rest: std::collections::VecDeque<String> = path.split('/').map(String::from).collect();
    while let Some(part) = rest.pop_front() {
        match part.as_str() {
            "" | "." => continue,
            ".." => {
                at.pop()?;
                continue;
            }
            _ => at.push(part),
        }
        let here = at.join("/");
        let Some(target) = links.get(&here) else {
            if !rest.is_empty() && !folders.contains(&here) {
                return None;
            }
            continue;
        };
        hops += 1;
        if hops > MAX_LINK_HOPS || target.starts_with('/') {
            return None;
        }
        // the link's target, from the link's folder, then what was left
        at.pop();
        let mut next: std::collections::VecDeque<String> =
            target.split('/').map(String::from).collect();
        next.append(&mut rest);
        rest = next;
    }
    Some(at)
}

/// Write a new file (never over one, never through a link), read-only from
/// the start: no write by its name reaches it, and only this one, through
/// the handle it was made with, fills it. The inode it was written to.
fn write_new(path: &Path, body: &[u8], executable: bool) -> std::io::Result<u64> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if executable { 0o555 } else { 0o444 })
        .open(path)?;
    file.write_all(body)?;
    Ok(file.metadata()?.ino())
}

/// Make every folder of a written tree read-only, deepest first: each
/// opened as the folder itself (never through a link) and changed through
/// that handle.
fn seal(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            seal(&entry.path())?;
        }
    }
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)?
        .set_permissions(std::fs::Permissions::from_mode(0o555))
}

/// Does the sealed tree under `root` (at `rel`, relative to the top) hold
/// only what was written — these folders, these files, each the inode its
/// write made (`files`), these links, each to its target (`links`)? Counts
/// what it found in `seen`.
fn holds_only(
    root: &Path,
    rel: &str,
    folders: &std::collections::HashSet<String>,
    files: &std::collections::HashMap<String, u64>,
    links: &std::collections::HashMap<String, String>,
    seen: &mut usize,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(read) = std::fs::read_dir(root.join(rel)) else {
        return false;
    };
    for entry in read {
        let Ok(entry) = entry else {
            return false;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            return false;
        };
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let Ok(meta) = entry.metadata() else {
            return false;
        };
        let kind = meta.file_type();
        let held = if kind.is_dir() {
            folders.contains(&path) && holds_only(root, &path, folders, files, links, seen)
        } else if kind.is_symlink() {
            *seen += 1;
            links.get(&path).is_some_and(|target| {
                std::fs::read_link(entry.path()).is_ok_and(|t| t.as_os_str() == target.as_str())
            })
        } else {
            *seen += 1;
            kind.is_file() && files.get(&path) == Some(&meta.ino())
        };
        if !held {
            return false;
        }
    }
    true
}

/// Remove a run's folder, its sealed folders made writable again first
/// (`unseal`).
pub(crate) fn remove_run_dir(dir: &Path) {
    unseal(dir);
    let _ = std::fs::remove_dir_all(dir);
}

/// How deep `unseal` goes (the commit's tree is far shallower).
const UNSEAL_DEPTH: usize = 512;

/// Make the folder `dir` and every folder under it writable again, walked
/// through DESCRIPTORS: each folder opened as itself (never through a
/// link), changed and listed through that handle, and each folder in it
/// opened from it the same way. A process the run left behind can swap a
/// folder for a link at any moment; where an open finds a link (or
/// anything but a folder) the walk stops there, so it never follows one out
/// of the run's folder.
fn unseal(dir: &Path) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;
    const FLAGS: libc::c_int =
        libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    fn at(folder: OwnedFd, depth: usize) {
        // SAFETY: `folder` is an open descriptor this function owns
        unsafe { libc::fchmod(folder.as_raw_fd(), 0o755) };
        if depth >= UNSEAL_DEPTH {
            return;
        }
        // its names, read through a copy of the handle the listing owns
        let mut names: Vec<std::ffi::CString> = Vec::new();
        // SAFETY: duplicates an open descriptor; the copy is handed to
        // fdopendir, which owns it from then on and closedir closes it
        unsafe {
            let copy = libc::dup(folder.as_raw_fd());
            if copy < 0 {
                return;
            }
            let listing = libc::fdopendir(copy);
            if listing.is_null() {
                libc::close(copy);
                return;
            }
            loop {
                let entry = libc::readdir(listing);
                if entry.is_null() {
                    break;
                }
                let name = std::ffi::CStr::from_ptr((*entry).d_name.as_ptr());
                if name.to_bytes() != b"." && name.to_bytes() != b".." {
                    names.push(name.to_owned());
                }
            }
            libc::closedir(listing);
        }
        for name in names {
            // SAFETY: opens a name relative to an open descriptor
            let child = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), FLAGS) };
            if child >= 0 {
                // SAFETY: `child` was just opened and is owned here alone
                at(unsafe { OwnedFd::from_raw_fd(child) }, depth + 1);
            }
        }
    }
    let Ok(top) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FLAGS)
        .open(dir)
    else {
        return;
    };
    at(OwnedFd::from(top), 0);
}

/// The blobs of these entries, by id, read raw from the run's own object
/// store (`cat-file --batch`).
fn read_blobs(
    cwd: &Path,
    store: &Path,
    entries: &[TreeEntry],
) -> Result<std::collections::HashMap<String, Vec<u8>>> {
    let mut wanted: Vec<&str> = entries
        .iter()
        .filter(|e| e.mode != "160000")
        .map(|e| e.sha.as_str())
        .collect();
    wanted.sort();
    wanted.dedup();
    let mut command = std::process::Command::new("git");
    command.env_clear().envs(crate::child_env::inherited());
    confine(&mut command, "");
    let mut child = command
        .arg(format!("--git-dir={}", store.display()))
        .args(["cat-file", "--batch"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("git couldn't start ({e})"))?;
    let input: String = wanted.iter().map(|s| format!("{s}\n")).collect();
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let mut out = std::io::BufReader::new(child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?);
    let mut blobs = std::collections::HashMap::new();
    let deadline = Instant::now() + GIT_WAIT;
    let result = (|| -> Result<()> {
        for sha in &wanted {
            if Instant::now() > deadline {
                return Err(anyhow!("reading the commit took too long"));
            }
            let mut header = String::new();
            out.read_line(&mut header)?;
            let mut parts = header.split_whitespace();
            let (Some(id), Some(kind), Some(size)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(anyhow!("{sha} is missing from the commit"));
            };
            let size: usize = size.parse()?;
            if id != *sha || kind != "blob" {
                return Err(anyhow!("{sha} isn't a file of the commit"));
            }
            let mut body = vec![0u8; size];
            out.read_exact(&mut body)?;
            let mut newline = [0u8; 1];
            out.read_exact(&mut newline)?;
            blobs.insert(sha.to_string(), body);
        }
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result.map(|()| blobs)
}

/* ————— the envelope, for a plain process ————— */

/// What holds of an agent's envelope for a procedure's process here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hold {
    /// Writes and the network are held by the platform sandbox.
    pub enforced: bool,
    /// Plain sentences: what doesn't hold, and why.
    pub notes: Vec<String>,
}

/// Pure: the envelope and whether the platform sandbox can run here.
pub fn hold_with(env: &Envelope, support: &super::envelope::Support) -> Hold {
    let mut notes = Vec::new();
    if !env.sandbox {
        notes.push(
            "The envelope's sandbox is off, so nothing holds the procedure's writes or its \
             network: each run is decided as \"other\" and asks first."
                .into(),
        );
    } else if !support.sandbox {
        notes.push(format!(
            "The sandbox can't run here ({}), so each run is unenforced and asks first.",
            support.why.as_deref().unwrap_or("this platform has none")
        ));
    }
    if env.network == Network::Allowlist {
        notes.push(
            "A plain process can't be held to a list of hosts (only Claude Code's own proxy \
             does that), so each run is unenforced and asks first. Use network none or open \
             for a procedure."
                .into(),
        );
    }
    Hold {
        enforced: notes.is_empty(),
        notes,
    }
}

pub fn hold(env: &Envelope) -> Hold {
    hold_with(env, &super::envelope::sandbox_support())
}

/// The classes a procedure run is decided under: `files` (it runs code
/// that can write in its folders), `web` when it can reach a host (the
/// network not `none`, or nothing holding it), and `other` when nothing
/// holds it at all — which asks by default.
pub fn classes(env: &Envelope, hold: &Hold) -> Vec<String> {
    let mut out = vec!["files".to_string()];
    if env.network != Network::None || !hold.enforced {
        out.push("web".into());
    }
    if !hold.enforced {
        out.push("other".into());
    }
    out
}

/// A path a sandbox profile can name: absolute, real (links resolved), and
/// free of characters the profile's quoting can't carry.
fn sandbox_path(p: &Path) -> Option<String> {
    let real = p.canonicalize().ok()?;
    let text = real.to_str()?.to_string();
    (!text.contains(['"', '\\', '\n', '\0'])).then_some(text)
}

/// The run folders a procedure's sandbox holds: every task's (`runs`,
/// `envelope::run_folders`), none of which it may write but `own`, its run's.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFolders {
    pub runs: String,
    pub own: String,
}

/// The macOS sandbox profile: everything as usual but writes, only into
/// the agent's working folder (`folder`) and `writable` (the run's own
/// folder, the envelope's write paths) — never the folder's own Claude Code
/// settings, nor another run's folder (should the working folder hold the
/// data home: another procedure runs its approved files from one) — and no
/// network at all when the envelope says none. Later rules win.
pub fn seatbelt_profile(
    folder: &str,
    writable: &[String],
    runs: &RunFolders,
    network_none: bool,
) -> String {
    let mut p =
        String::from("(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*");
    for dir in std::iter::once(folder.to_string()).chain(writable.iter().cloned()) {
        p.push_str(&format!("\n  (subpath \"{dir}\")"));
    }
    for dev in [
        "/dev/null",
        "/dev/zero",
        "/dev/tty",
        "/dev/stdout",
        "/dev/stderr",
        "/dev/dtracehelper",
    ] {
        p.push_str(&format!("\n  (literal \"{dev}\")"));
    }
    p.push_str("\n  (subpath \"/dev/fd\"))\n");
    p.push_str(&format!(
        "(deny file-write*\n  (literal \"{folder}/.claude/settings.json\")\n  (literal \"{folder}/.claude/settings.local.json\"))\n"
    ));
    p.push_str(&format!(
        "(deny file-write* (subpath \"{}\"))\n(allow file-write* (subpath \"{}\"))\n",
        runs.runs, runs.own
    ));
    if network_none {
        p.push_str("(deny network*)\n");
    }
    p
}

/// The Linux sandbox's arguments, before `--` and the program. Reads
/// nothing on disk: whether the folder's own settings exist is bubblewrap's
/// to find (`--ro-bind-try`), in its own process — `.claude` can be a mount
/// that never answers, which no thread of the daemon may touch. Another
/// run's folder is bound read-only over whatever made it writable, then the
/// run's own again.
///
/// NEVER `--new-session`: it starts the script in a session — and a
/// process group — of its own, so `kill_group` (the run's group, led by
/// bubblewrap) would never reach the script nor what it starts, and those
/// would outlive the run on every end (`--die-with-parent` kills only the
/// script, never its children). What it guards against — input pushed into
/// the terminal the daemon was started from — is kept by the run starting a
/// session of its own without one (`own_session`), which bubblewrap and the
/// script share.
pub fn bwrap_args(
    folder: &str,
    writable: &[String],
    runs: &RunFolders,
    network_none: bool,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "--die-with-parent",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for dir in std::iter::once(folder.to_string()).chain(writable.iter().cloned()) {
        args.extend(["--bind".into(), dir.clone(), dir]);
    }
    for own in [".claude/settings.json", ".claude/settings.local.json"] {
        let path = format!("{folder}/{own}");
        args.extend(["--ro-bind-try".into(), path.clone(), path]);
    }
    args.extend([
        "--ro-bind".into(),
        runs.runs.clone(),
        runs.runs.clone(),
        "--bind".into(),
        runs.own.clone(),
        runs.own.clone(),
    ]);
    if network_none {
        args.push("--unshare-net".into());
    }
    args
}

/// How one run starts: the program and its arguments (the sandbox's, then
/// the script), whether its envelope holds, the secrets it gets, where it
/// runs (the commit's files) and its temp folder.
#[derive(Debug)]
pub struct Plan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub hold: Hold,
    pub secrets: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub tmp: PathBuf,
}

/// Plan a run of the exported commit for this agent: `workdir` its working
/// folder, `run_dir` the run's own folder (holding the commit's files and
/// `tmp`, its temp folder, both made by the caller). A writable path that
/// has come to lead into the data home (`data_home`) since it was checked
/// is never handed to the sandbox (`Envelope::without_paths_into`, as
/// `run_plan` does). Separate so tests can check it.
pub fn plan(
    agent: &AgentRow,
    workdir: &Path,
    exported: &Exported,
    run_dir: &Path,
    tmp: &Path,
    data_home: &Path,
) -> Plan {
    let env = Envelope::of(agent).without_paths_into(data_home);
    let mut hold = hold(&env);
    let script = exported.script.display().to_string();
    let paths = (|| {
        let folder = sandbox_path(workdir)?;
        let own = sandbox_path(run_dir)?;
        let runs = RunFolders {
            runs: sandbox_path(run_dir.parent()?)?,
            own: own.clone(),
        };
        let mut writable = vec![own];
        for p in &env.write_paths {
            let p = super::expand_home(p);
            // a path not made yet can't be bound: it stays unwritable — and
            // so does one that doesn't answer (it can be a mount of its own,
            // which no thread of the daemon may touch past `mount_alive`)
            if !crate::virtual_source::mount_alive(&p) {
                continue;
            }
            if let Some(real) = sandbox_path(&p) {
                writable.push(real);
            }
        }
        Some((folder, writable, runs))
    })();
    let (program, args) = match (&paths, hold.enforced) {
        (Some((folder, writable, runs)), true) if cfg!(target_os = "macos") => (
            PathBuf::from("/usr/bin/sandbox-exec"),
            vec![
                "-p".to_string(),
                seatbelt_profile(folder, writable, runs, env.network == Network::None),
                script,
            ],
        ),
        (Some((folder, writable, runs)), true) => {
            let mut args = bwrap_args(folder, writable, runs, env.network == Network::None);
            args.push("--".into());
            args.push(script);
            (PathBuf::from("bwrap"), args)
        }
        (None, true) => {
            hold.enforced = false;
            hold.notes.push(
                "A folder of its envelope can't be named to the sandbox, so the run is \
                 unenforced and asks first."
                    .into(),
            );
            (exported.script.clone(), Vec::new())
        }
        _ => (exported.script.clone(), Vec::new()),
    };
    Plan {
        program,
        args,
        hold,
        secrets: super::envelope::run_env(&env),
        cwd: exported.root.clone(),
        tmp: tmp.to_path_buf(),
    }
}

/* ————— one run ————— */

/// Why a run didn't give a report.
#[derive(Debug, Clone, PartialEq)]
pub enum FailureKind {
    /// It exited with this code (None: killed by a signal).
    Exit(Option<i32>),
    /// It ran past its time limit and was stopped.
    Timeout(u64),
    /// Its stdout began as JSON and wasn't.
    Unparseable,
    /// The approved commit can't be read from git (`export`): the order
    /// waits for the owner.
    Unavailable(String),
    /// It couldn't be started here, or no longer within what it was
    /// decided under: nothing ran.
    NotRun(String),
}

/// A run that gave no report: why, and the last lines of its stderr.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub kind: FailureKind,
    pub stderr_tail: String,
}

impl Failure {
    /// A failure the agent is woken to fix (the code failed), as against
    /// one the owner must act on (the commit can't be read) or nothing that
    /// ran.
    pub fn wakes_the_agent(&self) -> bool {
        matches!(
            self.kind,
            FailureKind::Exit(_) | FailureKind::Timeout(_) | FailureKind::Unparseable
        )
    }

    /// A few words, never output.
    pub fn describe(&self) -> String {
        match &self.kind {
            FailureKind::Exit(Some(code)) => format!("it exited with code {code}"),
            FailureKind::Exit(None) => "it was stopped by a signal".into(),
            FailureKind::Timeout(secs) => format!("it ran past its time limit ({secs}s)"),
            FailureKind::Unparseable => "its output began as JSON but wasn't valid JSON".into(),
            FailureKind::Unavailable(why) => format!("{UNAVAILABLE_PREFIX}: {why}"),
            FailureKind::NotRun(why) => why.clone(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

impl std::error::Error for Failure {}

/// How a refused run's reason begins when its approved commit can't be
/// read.
pub const UNAVAILABLE_PREFIX: &str = "waiting: the procedure's approved commit can't be run";

/// What a run gave: its report (stdout; JSON kept as JSON).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub text: String,
    pub json: Option<Value>,
}

/// Its stdout read as a report. Pure.
pub fn read_report(stdout: &[u8], cut: bool) -> std::result::Result<Report, FailureKind> {
    let text = String::from_utf8_lossy(stdout).into_owned();
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if cut {
            return Err(FailureKind::Unparseable);
        }
        return serde_json::from_str::<Value>(trimmed)
            .map(|json| Report {
                text: serde_json::to_string_pretty(&json).unwrap_or_else(|_| trimmed.to_string()),
                json: Some(json),
            })
            .map_err(|_| FailureKind::Unparseable);
    }
    Ok(Report {
        text: if trimmed.is_empty() {
            "(the procedure printed nothing)".into()
        } else if cut {
            format!("{trimmed}\n[… cut at {} KB]", STDOUT_MAX / 1024)
        } else {
            trimmed.to_string()
        },
        json: None,
    })
}

/// Output with the values of the secrets it was given taken out, and any
/// credential-shaped token: a run's report and errors become memories.
pub fn scrub(text: &str, secrets: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (name, value) in secrets {
        if value.chars().count() >= 4 {
            out = out.replace(value.as_str(), &format!("[secret {name}]"));
        }
    }
    hearthloom_core::secrets::redact_secrets(&out)
}

/// The last lines of a stream's tail, at most `n`.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Why a procedure doesn't run where the daemon runs as root.
pub const ROOT_REFUSAL: &str = "this node runs Hearthloom as root, where a procedure's approved \
     files can't be kept read-only against another agent's writes — run Hearthloom as an \
     ordinary user to run procedures";

#[cfg(test)]
thread_local! {
    static ROOT_FOR_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tests: answer `runs_as_root` with this (None: the real answer). Per
/// thread.
#[cfg(test)]
pub(crate) fn pretend_root_for_test(root: Option<bool>) {
    ROOT_FOR_TEST.with(|r| r.set(root));
}

/// Does this daemon run as root? Its procedures' files are kept from other
/// runs' write tools by being read-only (`seal`; a write decided before a
/// link was swapped is refused by the system) — which root passes, and the
/// agents it starts run as root too. So a procedure doesn't run there.
pub(crate) fn runs_as_root() -> bool {
    #[cfg(test)]
    if let Some(root) = ROOT_FOR_TEST.with(|r| r.get()) {
        return root;
    }
    // SAFETY: reads the process's own effective user id
    unsafe { libc::geteuid() == 0 }
}

/// RUN ONE PROCEDURE: the approved commit read from git (`export`), then
/// the process under its envelope. The caller (the runner) has decided the
/// task may run. Err(Failure) for a run that gave no report. Never where
/// the daemon runs as root (`runs_as_root`).
pub async fn run(
    state: &AppState,
    agent: &AgentRow,
    task: &AgentTaskRow,
) -> std::result::Result<Report, Failure> {
    let not_run = |why: String| Failure {
        kind: FailureKind::NotRun(why),
        stderr_tail: String::new(),
    };
    if runs_as_root() {
        return Err(not_run(ROOT_REFUSAL.into()));
    }
    let order = task
        .order_id
        .as_deref()
        .and_then(|id| state.store.order(id).ok().flatten())
        .ok_or_else(|| not_run("its order is gone".into()))?;
    let procedure =
        Procedure::of(&order).ok_or_else(|| not_run("its order names no procedure".into()))?;
    let workdir = super::workdir(&agent.config)
        .ok_or_else(|| not_run(format!("{} has no working folder on this node", agent.name)))?;
    // the run's own folder: the commit's files, its object store, its temp
    let run_dir = super::envelope::scratch_dir(state, &task.id);
    remove_run_dir(&run_dir);
    std::fs::create_dir_all(&run_dir).map_err(|e| not_run(format!("its run folder: {e}")))?;
    let _cleanup = RemoveOnDrop(run_dir.clone());
    let exported = {
        let (workdir, procedure, run_dir) = (workdir.clone(), procedure.clone(), run_dir.clone());
        tokio::task::spawn_blocking(move || export(&workdir, &procedure, &run_dir))
            .await
            .unwrap_or_else(|_| Err("reading it couldn't finish".into()))
    };
    let exported = exported.map_err(|why| Failure {
        kind: FailureKind::Unavailable(why),
        stderr_tail: String::new(),
    })?;
    let tmp = run_dir.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| not_run(format!("its temp folder: {e}")))?;
    // off the runtime: planning probes the envelope's write paths
    // (`mount_alive`, and where each lands — child processes given two
    // seconds each)
    let plan = {
        let (agent, workdir, exported, run_dir, tmp, data_home) = (
            agent.clone(),
            workdir.clone(),
            exported.clone(),
            run_dir.clone(),
            tmp.clone(),
            state.home.root().to_path_buf(),
        );
        tokio::task::spawn_blocking(move || {
            plan(&agent, &workdir, &exported, &run_dir, &tmp, &data_home)
        })
        .await
        .map_err(|_| not_run("its run couldn't be planned".into()))?
    };
    // decided under what held then: a run that would hold less now waits
    // for its next decision instead of running past it
    let decided = &task.classes;
    let needs = classes(&Envelope::of(agent), &plan.hold);
    if let Some(more) = needs.iter().find(|c| !decided.contains(c)) {
        return Err(not_run(format!(
            "its envelope holds less than when this run was decided (it would now need \
             \"{more}\") — the next run is decided again"
        )));
    }
    let timeout = Duration::from_secs(procedure.timeout_secs.clamp(5, MAX_TIMEOUT_SECS));
    let mut command = tokio::process::Command::new(&plan.program);
    command
        .args(&plan.args)
        .env_clear()
        .envs(crate::child_env::inherited())
        .envs(plan.secrets.iter().cloned())
        .env("TMPDIR", &plan.tmp)
        .env("HEARTHLOOM_WORKDIR", &workdir)
        .current_dir(&plan.cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    own_session(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| not_run(format!("it couldn't be started ({e})")))?;
    let pid = child.id();
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let out = Captured::default();
    let err = Captured::default();
    let readers = [
        tokio::spawn(read_bounded(stdout, STDOUT_MAX, false, out.clone())),
        tokio::spawn(read_bounded(stderr, STDERR_MAX, true, err.clone())),
    ];
    let started = Instant::now();
    let deadline = started + timeout;
    // ITS PROCESS IS WAITED ON ONLY AT THE END: until then its pid — and its
    // group's id — stay its own, so `kill_group` reaches only what the run
    // left behind, never a group that took the id after (`kill_group`
    // signals no group whose leader was waited on)
    let ended = loop {
        match crate::child_env::ended_unreaped(pid) {
            Ok(true) => break true,
            Ok(false) => {}
            Err(_) => {
                kill_group(pid);
                let _ = child.start_kill();
                break false;
            }
        }
        let stopped =
            !matches!(state.store.agent_task(&task.id), Ok(Some(t)) if t.status == "running");
        if Instant::now() >= deadline || stopped {
            kill_group(pid);
            let _ = child.start_kill();
            if stopped {
                let _ = child.wait().await;
                readers.iter().for_each(|r| r.abort());
                return Err(not_run("stopped".into()));
            }
            break false;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    // NOTHING IT STARTED OUTLIVES IT, however it ended: what it left in its
    // process group goes with it — also when the script exited on its own
    // and a child it started (`cmd >/dev/null 2>&1 &`) closed its output,
    // so that nothing below holds the run open. Its leader not yet waited
    // on, the id names no other process.
    kill_group(pid);
    // THE DEADLINE COVERS THE OUTPUT TOO. A run that left nothing behind
    // has closed its output already, and its group is gone now. Only a
    // process that left the group can still hold the output open: it is
    // read only until the deadline, so such a process can't hold the run
    // or the runner past it
    let [out_reader, err_reader] = readers;
    let (out_abort, err_abort) = (out_reader.abort_handle(), err_reader.abort_handle());
    let mut drain = Box::pin(async {
        let _ = out_reader.await;
        let _ = err_reader.await;
    });
    let mut drained = tokio::time::timeout(Duration::from_millis(100), &mut drain)
        .await
        .is_ok();
    if !drained {
        kill_group(pid);
        let left = deadline
            .saturating_duration_since(Instant::now())
            .max(DRAIN_GRACE);
        drained = tokio::time::timeout(left, &mut drain).await.is_ok();
    }
    if !drained {
        out_abort.abort();
        err_abort.abort();
    }
    // only now is it waited on (it has ended, or was killed): its group is
    // never signalled after this
    let status = child.wait().await.ok().filter(|_| ended);
    let (stdout, cut) = out.take();
    let (stderr, _) = err.take();
    let stderr_tail = scrub(&String::from_utf8_lossy(&stderr), &plan.secrets);
    let Some(status) = status.filter(|_| drained) else {
        return Err(Failure {
            kind: FailureKind::Timeout(timeout.as_secs()),
            stderr_tail,
        });
    };
    if !status.success() {
        return Err(Failure {
            kind: FailureKind::Exit(status.code()),
            stderr_tail,
        });
    }
    let scrubbed = scrub(&String::from_utf8_lossy(&stdout), &plan.secrets);
    read_report(scrubbed.as_bytes(), cut).map_err(|kind| Failure { kind, stderr_tail })
}

/// How long the output may still be read after a run's deadline (or after
/// it was stopped at it): the pipes close as soon as its group is gone.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// One stream's capture so far — kept where the run can take it even when
/// the reading was cut off at the deadline.
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<(Vec<u8>, bool)>>);

impl Captured {
    fn take(&self) -> (Vec<u8>, bool) {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

/// Read a stream to its end into `into`, keeping at most `max` bytes — its
/// head, or (`tail`) its end — and whether anything was left out.
async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(
    mut stream: R,
    max: usize,
    tail: bool,
    into: Captured,
) {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 8192];
    loop {
        let n = match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut kept = into.0.lock().unwrap_or_else(|p| p.into_inner());
        kept.0.extend_from_slice(&buf[..n]);
        if kept.0.len() > max {
            kept.1 = true;
            if tail {
                let drop = kept.0.len() - max;
                kept.0.drain(..drop);
            } else {
                kept.0.truncate(max);
            }
        }
    }
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        remove_run_dir(&self.0);
    }
}

/// The procedure part of an order's view: what it names, what the owner
/// approved, and — where its agent lives — the commit the folder is at,
/// what a new one changes, and whether its envelope holds. Sync (runs
/// git); call off the runtime.
pub fn status(state: &AppState, order: &OrderRow) -> Option<Value> {
    let procedure = Procedure::of(order)?;
    let mut out = json!({
        "path": procedure.path,
        "commit": procedure.commit,
        "approved_at": procedure.approved_at,
        "timeout_secs": procedure.timeout_secs,
    });
    let Ok(Some(agent)) = state.store.agent(&order.agent_id) else {
        out["here"] = json!(false);
        return Some(out);
    };
    out["here"] = json!(true);
    let env = Envelope::of(&agent);
    let hold = hold(&env);
    out["enforced"] = json!(hold.enforced);
    out["notes"] = json!(hold.notes);
    out["classes"] = json!(classes(&env, &hold));
    let Some(workdir) = super::workdir(&agent.config) else {
        return Some(out);
    };
    if !crate::virtual_source::mount_alive(&workdir) {
        return Some(out);
    }
    let head = head(&workdir);
    out["head"] = json!(head);
    // ready: the approved commit is in the folder's history (each run
    // reads it from there)
    out["ready"] = json!(procedure
        .commit
        .as_deref()
        .is_some_and(|c| resolve(&workdir, c).ok().as_deref() == Some(c)));
    if let Some(head) = head.filter(|h| Some(h) != procedure.commit.as_ref()) {
        out["pending"] = diff_summary(&workdir, procedure.commit.as_deref(), &head)
            .unwrap_or_else(|e| json!({"error": format!("{e:#}")}));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_procedure_path_stays_inside_its_folder() {
        assert_eq!(
            check_path("./scripts/digest.sh").unwrap(),
            "scripts/digest.sh"
        );
        for bad in [
            "",
            "/usr/bin/env",
            "../outside.sh",
            "scripts/../../x",
            ".git/hooks/pre-commit",
            "a\"b",
            "a//b",
        ] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        assert!(Procedure::check(&json!({"path": "run.sh", "commit": "ab"}), None).is_err());
        let held = Procedure {
            path: "run.sh".into(),
            commit: Some("a".repeat(40)),
            approved_at: Some("2026-11-15T00:00:00Z".into()),
            timeout_secs: 60,
        };
        let same = Procedure::check(&json!({"path": "run.sh"}), Some(&held)).unwrap();
        assert_eq!(
            same.commit, held.commit,
            "the same script keeps its approval"
        );
        let other = Procedure::check(&json!({"path": "other.sh"}), Some(&held)).unwrap();
        assert_eq!(other.commit, None, "another script needs a new approval");
    }

    #[test]
    fn test_a_commits_paths_and_links_stay_inside_it() {
        assert!(plain_relative("a/b.sh"));
        for bad in ["", "/a", "../a", "a/../b", "a//b", "./a"] {
            assert!(!plain_relative(bad), "{bad:?}");
        }
        assert!(link_stays_inside("lib/a.sh", "b.sh"));
        assert!(link_stays_inside("lib/a.sh", "../run.sh"));
        assert!(!link_stays_inside("lib/a.sh", "../../x"));
        assert!(!link_stays_inside("a.sh", "../x"));
        assert!(!link_stays_inside("a.sh", "/etc/passwd"));
        assert!(!link_stays_inside("a.sh", ""));
    }

    /// A LINK'S WHOLE CHAIN STAYS INSIDE THE COMMIT: each link can read as
    /// inside alone (`d/up -> ..` from `d`, a target that counts its own
    /// way back down) while following one through the other climbs out.
    /// Followed through the commit's own links, a loop is refused too.
    #[test]
    fn test_a_chain_of_links_is_followed_to_its_end() {
        let links = |pairs: &[(&str, &str)]| -> std::collections::HashMap<String, String> {
            pairs
                .iter()
                .map(|(p, t)| (p.to_string(), t.to_string()))
                .collect()
        };
        // the folders of a commit holding these links and files
        let folders = |links: &std::collections::HashMap<String, String>, files: &[&str]| {
            let entries: Vec<TreeEntry> = links
                .keys()
                .map(String::as_str)
                .chain(files.iter().copied())
                .map(|path| TreeEntry {
                    mode: "100644".into(),
                    sha: String::new(),
                    size: 0,
                    path: path.into(),
                })
                .collect();
            commit_folders(&entries)
        };
        let climbs = links(&[
            ("d/up", ".."),
            ("helper.sh", "d/up/../../other-task/tree/helper.sh"),
        ]);
        let none = folders(&climbs, &[]);
        assert!(link_stays_inside("d/up", ".."));
        assert!(link_stays_inside(
            "helper.sh",
            "d/up/../../other-task/tree/helper.sh"
        ));
        assert_eq!(resolve_in_commit("d/up", &climbs, &none), Some(vec![]));
        assert_eq!(resolve_in_commit("helper.sh", &climbs, &none), None);
        // through the same link, down again: inside
        let fine = links(&[("d/up", ".."), ("lib2.sh", "d/up/lib/a.sh")]);
        assert_eq!(
            resolve_in_commit("lib2.sh", &fine, &folders(&fine, &["lib/a.sh"])),
            Some(vec!["lib".to_string(), "a.sh".to_string()])
        );
        // padding that counts its way back up lexically
        let padded = links(&[
            ("d/up", ".."),
            ("x", "d/up/d/up/d/up/../../../../../../Volumes/away/f"),
        ]);
        assert_eq!(
            resolve_in_commit("x", &padded, &folders(&padded, &[])),
            None
        );
        // a loop
        let looped = links(&[("a", "b"), ("b", "a")]);
        assert_eq!(
            resolve_in_commit("a", &looped, &folders(&looped, &[])),
            None
        );
    }

    /// A NAME ONLY A CASE-INSENSITIVE DISK TAKES AS THE COMMIT'S: `D/UP` is
    /// `d/up` there, a link to the top, so a target through it climbs out
    /// where the walk saw two plain folders. A walk goes on only through the
    /// commit's own folders and links, spelled as the commit spells them;
    /// a last name it doesn't hold only dangles (or names one of its files).
    #[test]
    fn test_a_link_never_goes_on_through_a_name_the_commit_doesnt_spell() {
        let links = |pairs: &[(&str, &str)]| -> std::collections::HashMap<String, String> {
            pairs
                .iter()
                .map(|(p, t)| (p.to_string(), t.to_string()))
                .collect()
        };
        let entries = |links: &std::collections::HashMap<String, String>, files: &[&str]| {
            let entries: Vec<TreeEntry> = links
                .keys()
                .map(String::as_str)
                .chain(files.iter().copied())
                .map(|path| TreeEntry {
                    mode: "100644".into(),
                    sha: String::new(),
                    size: 0,
                    path: path.into(),
                })
                .collect();
            commit_folders(&entries)
        };
        let aliased = links(&[
            ("d/up", ".."),
            ("helper.sh", "D/UP/../../tk_other/tree/lib.sh"),
        ]);
        assert!(link_stays_inside(
            "helper.sh",
            "D/UP/../../tk_other/tree/lib.sh"
        ));
        assert_eq!(
            resolve_in_commit("helper.sh", &aliased, &entries(&aliased, &["lib.sh"])),
            None
        );
        // `D` a folder of the commit too: `UP` still isn't
        assert_eq!(
            resolve_in_commit(
                "helper.sh",
                &aliased,
                &entries(&aliased, &["lib.sh", "D/x.sh"])
            ),
            None
        );
        // an alias as a link's last name, gone on through by another link
        let chained = links(&[("d/up", ".."), ("a", "d/UP"), ("helper.sh", "a/../x")]);
        assert_eq!(
            resolve_in_commit("helper.sh", &chained, &entries(&chained, &[])),
            None
        );
        // the same spelled as the commit spells it: inside
        let spelled = links(&[("d/up", ".."), ("helper.sh", "d/up/lib.sh")]);
        assert_eq!(
            resolve_in_commit("helper.sh", &spelled, &entries(&spelled, &["lib.sh"])),
            Some(vec!["lib.sh".to_string()])
        );
    }

    /// What holds for a plain process: the sandbox on and possible here,
    /// and a network it can hold (never a host list); anything else is
    /// unenforced and adds `other`, which asks by default.
    #[test]
    fn test_what_holds_for_a_plain_process() {
        let can = super::super::envelope::Support {
            sandbox: true,
            why: None,
        };
        let cannot = super::super::envelope::Support {
            sandbox: false,
            why: Some("none here".into()),
        };
        let none = Envelope {
            network: Network::None,
            sandbox: true,
            ..Default::default()
        };
        let held = hold_with(&none, &can);
        assert!(held.enforced);
        assert_eq!(classes(&none, &held), ["files"]);
        let open = Envelope {
            network: Network::Open,
            sandbox: true,
            ..Default::default()
        };
        assert_eq!(classes(&open, &hold_with(&open, &can)), ["files", "web"]);
        for (env, support) in [
            (none.clone(), &cannot),
            (
                Envelope {
                    sandbox: false,
                    ..none.clone()
                },
                &can,
            ),
            (
                Envelope {
                    network: Network::Allowlist,
                    hosts: vec!["api.example.com".into()],
                    sandbox: true,
                    ..Default::default()
                },
                &can,
            ),
        ] {
            let h = hold_with(&env, support);
            assert!(!h.enforced, "{env:?}");
            assert!(!h.notes.is_empty());
            assert_eq!(classes(&env, &h), ["files", "web", "other"]);
        }
    }

    fn runs() -> RunFolders {
        RunFolders {
            runs: "/h/agents/scratch".into(),
            own: "/h/agents/scratch/tk_1".into(),
        }
    }

    #[test]
    fn test_the_sandbox_profiles_hold_writes_and_the_network() {
        let p = seatbelt_profile("/w", &["/t".into()], &runs(), true);
        assert!(p.contains("(deny file-write*)"));
        assert!(p.contains("(subpath \"/w\")") && p.contains("(subpath \"/t\")"));
        assert!(p.contains("(deny network*)"));
        assert!(p.contains("/w/.claude/settings.json"));
        assert!(!seatbelt_profile("/w", &[], &runs(), false).contains("network"));
        let a = bwrap_args("/w", &["/t".into()], &runs(), true);
        assert!(a.windows(3).any(|w| w == ["--ro-bind", "/", "/"]));
        assert!(a.windows(3).any(|w| w == ["--bind", "/w", "/w"]));
        assert!(a.contains(&"--unshare-net".to_string()));
        assert!(!bwrap_args("/w", &[], &runs(), false).contains(&"--unshare-net".to_string()));
    }

    /// THE SCRIPT STAYS IN THE RUN'S PROCESS GROUP UNDER BUBBLEWRAP: no
    /// `--new-session`, which would start it in a group of its own that
    /// `kill_group` never reaches (the run's own session stands in for it).
    #[test]
    fn test_bubblewrap_keeps_the_script_in_the_runs_group() {
        for network_none in [true, false] {
            let a = bwrap_args("/w", &["/t".into()], &runs(), network_none);
            assert!(!a.contains(&"--new-session".to_string()), "{a:?}");
            assert!(a.contains(&"--die-with-parent".to_string()));
        }
    }

    /// A RUN IS A SESSION OF ITS OWN: the process a run starts leads a new
    /// session and a new process group, both named by its pid — the group
    /// `kill_group` signals — so it has no controlling terminal, and what it
    /// starts shares the group.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_a_run_starts_a_session_and_group_of_its_own() {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command
            .arg("5")
            .env_clear()
            .envs(crate::child_env::inherited())
            .kill_on_drop(true);
        own_session(&mut command);
        let mut child = command.spawn().unwrap();
        let pid = child.id().unwrap() as i32;
        // SAFETY: reads another process's ids
        let (sid, group, ours) =
            unsafe { (libc::getsid(pid), libc::getpgid(pid), libc::getsid(0)) };
        kill_group(child.id());
        let _ = child.wait().await;
        assert_eq!(sid, pid, "a session of its own");
        assert_eq!(group, pid, "a process group of its own");
        assert_ne!(sid, ours, "not the daemon's session");
    }

    /// ON LINUX, UNDER BUBBLEWRAP, NOTHING THE SCRIPT STARTS OUTLIVES THE
    /// RUN: a script that leaves a background child is stopped with its run's
    /// group, and the child goes with it. Skipped where bubblewrap can't
    /// start here (no user namespaces, as in many containers).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn test_under_bubblewrap_a_scripts_child_goes_with_its_group() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (folder, scratch) = (root.join("work"), root.join("scratch"));
        let own = scratch.join("tk_1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let runs = RunFolders {
            runs: scratch.display().to_string(),
            own: own.display().to_string(),
        };
        let pid_file = folder.join("child.pid");
        let mut args = bwrap_args(&folder.display().to_string(), &[], &runs, false);
        args.extend([
            "--".to_string(),
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!(
                "sleep 60 >/dev/null 2>&1 & echo $! > '{}'; sleep 60",
                pid_file.display()
            ),
        ]);
        let mut command = tokio::process::Command::new("bwrap");
        command
            .args(&args)
            .env_clear()
            .envs(crate::child_env::inherited())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        own_session(&mut command);
        let Ok(mut child) = command.spawn() else {
            eprintln!("skipped: no bwrap here");
            return;
        };
        let mut started = false;
        for _ in 0..50 {
            if std::fs::read_to_string(&pid_file).is_ok_and(|p| !p.trim().is_empty()) {
                started = true;
                break;
            }
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !started {
            kill_group(child.id());
            eprintln!("skipped: bwrap can't start a sandbox here");
            return;
        }
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        kill_group(child.id());
        let _ = child.wait().await;
        // SAFETY: signal 0 only asks whether the process exists
        let alive = || unsafe { libc::kill(pid, 0) } == 0;
        let mut gone = false;
        for _ in 0..30 {
            if !alive() {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !gone {
            // SAFETY: the test's own leftover child
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(gone, "the script's child outlived its run's group");
    }

    /// ANOTHER RUN'S FOLDER ISN'T A PROCEDURE'S TO WRITE, even when its
    /// working folder holds the data home: denied after everything its
    /// envelope allows (later rules and binds win), its own folder allowed
    /// again after that.
    #[test]
    fn test_the_sandbox_profiles_keep_other_runs_folders_unwritable() {
        let p = seatbelt_profile("/h", &["/h/agents/scratch/tk_1".into()], &runs(), true);
        let deny = p
            .find("(deny file-write* (subpath \"/h/agents/scratch\"))")
            .expect("the run folders are denied");
        let allow_own = p
            .find("(allow file-write* (subpath \"/h/agents/scratch/tk_1\"))")
            .expect("its own is allowed again");
        let allow_folder = p.find("(subpath \"/h\")").unwrap();
        assert!(allow_folder < deny && deny < allow_own, "{p}");
        let a = bwrap_args("/h", &["/h/agents/scratch/tk_1".into()], &runs(), true);
        let at = |w: [&str; 3]| a.windows(3).rposition(|x| x == w).unwrap();
        let folder = at(["--bind", "/h", "/h"]);
        let ro = at(["--ro-bind", "/h/agents/scratch", "/h/agents/scratch"]);
        let own = at(["--bind", "/h/agents/scratch/tk_1", "/h/agents/scratch/tk_1"]);
        assert!(folder < ro && ro < own, "{a:?}");
    }

    /// PLANNING A LINUX RUN READS NOTHING IN THE WORKING FOLDER: its own
    /// settings are bound read-only by bubblewrap if they exist
    /// (`--ro-bind-try`), so `.claude` — a mount of its own that may never
    /// answer — is never looked at by the daemon. The arguments are the same
    /// whether the settings are there or not.
    #[test]
    fn test_planning_a_linux_sandbox_never_looks_in_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let with = tmp.path().join("with");
        std::fs::create_dir_all(with.join(".claude")).unwrap();
        std::fs::write(with.join(".claude/settings.json"), "{}").unwrap();
        let without = tmp.path().join("without");
        std::fs::create_dir_all(&without).unwrap();
        let shape = |folder: &Path| {
            let folder = folder.display().to_string();
            bwrap_args(&folder, &[], &runs(), true)
                .into_iter()
                .map(|a| a.replace(&folder, "<folder>"))
                .collect::<Vec<_>>()
        };
        let args = shape(&without);
        assert_eq!(args, shape(&with), "the same, there or not");
        for own in [".claude/settings.json", ".claude/settings.local.json"] {
            let path = format!("<folder>/{own}");
            assert!(
                args.windows(3)
                    .any(|w| w == ["--ro-bind-try", path.as_str(), path.as_str()]),
                "{args:?}"
            );
        }
    }

    #[test]
    fn test_a_report_is_text_or_json() {
        assert_eq!(read_report(b"  done\n", false).unwrap().text, "done");
        let r = read_report(br#"{"new": 3}"#, false).unwrap();
        assert_eq!(r.json, Some(json!({"new": 3})));
        assert_eq!(
            read_report(b"{\"new\": ", false).unwrap_err(),
            FailureKind::Unparseable
        );
        assert_eq!(
            read_report(br#"{"new": 3}"#, true).unwrap_err(),
            FailureKind::Unparseable,
            "JSON cut short isn't JSON"
        );
        assert!(read_report(b"", false).unwrap().text.contains("nothing"));
        let s = scrub(
            "token=sekrit-value and hl_abcdefghijklmnop",
            &[("DEMO_TOKEN".into(), "sekrit-value".into())],
        );
        assert!(!s.contains("sekrit-value") && s.contains("[secret DEMO_TOKEN]"));
        assert!(!s.contains("hl_abcdefghijklmnop"));
    }

    /// CLEANUP NEVER FOLLOWS A LINK OUT OF THE RUN: a process the run left
    /// behind swaps a folder of its temp folder for a link to a private
    /// folder elsewhere, after it was listed as a folder. Where the walk
    /// opens it, it meets the link and stops: nothing outside is made
    /// writable. The run's own sealed folders are still opened and removed.
    #[test]
    fn test_cleanup_never_follows_a_link_out_of_the_run() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(outside.join("private")).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for p in [outside.join("private"), outside.clone()] {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let run = tmp.path().join("run");
        std::fs::create_dir_all(run.join("tree/a/b")).unwrap();
        std::fs::create_dir_all(run.join("tmp")).unwrap();
        seal(&run.join("tree")).unwrap();
        std::os::unix::fs::symlink(&outside, run.join("tmp/d")).unwrap();
        // the swapped folder, as the walk meets it
        unseal(&run.join("tmp/d"));
        assert_eq!(mode(&outside), 0o700);
        assert_eq!(mode(&outside.join("private")), 0o700);
        // the whole run's cleanup
        remove_run_dir(&run);
        assert!(!run.exists(), "its sealed folders are removed too");
        assert_eq!(mode(&outside), 0o700);
        assert_eq!(mode(&outside.join("private")), 0o700);
        assert!(outside.join("private").is_dir());
    }
}
