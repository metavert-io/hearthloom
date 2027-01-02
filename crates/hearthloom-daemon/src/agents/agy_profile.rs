//! WHAT AN ANTIGRAVITY RUN IS HELD BY: the settings folder Hearthloom writes
//! for each run (`--gemini-dir`), made from the agent's envelope. Three files:
//!
//! - `antigravity-cli/settings.json`: asks about everything (`toolPermission:
//!   strict`), its terminal sandbox on, and the rules that sandbox is made
//!   from — what may be opened (`allow`) and what stays shut inside it
//!   (`deny`);
//! - `config/hooks.json`: Hearthloom's own hook, asked before every tool
//!   call (agy_app.rs);
//! - `config/agents/hearthloom.md`: the four tools it has (read, edit, write,
//!   run). An MCP server it is handed adds its own.
//!
//! THE PROJECT IS OPENED BY RULES, NEVER AS A WORKSPACE: the session starts
//! in an empty folder of the run's. Antigravity runs the hooks and loads the
//! instructions of a folder it is started in or given as a workspace, without
//! asking; of one it only has rules for, it loads nothing.
//!
//! What the rules open: the working folder, the envelope's write paths, the
//! run's temp folder, and, to read, git's settings in the home folder and the
//! file that says where Apple's command line tools are. What they
//! shut again: what git or a coding agent trusts (`.git/hooks`,
//! `.git/config`, `.claude` and the like) and `.env`, in each of these
//! folders and in every repository found inside them when the run starts, and
//! what a link of such a name leads to; the same of the home folder's, where
//! a link keeps it in one of these folders; the developer caches the sandbox
//! would leave writable; Hearthloom's data.
//!
//! WHAT THIS DOES NOT HOLD, said on the agent's page (`envelope.rs`):
//! - Antigravity's own file tools run outside the sandbox, and after
//!   Hearthloom's yes they obey none of these rules: each file they open is
//!   judged by Hearthloom instead (agy_app.rs), which is told what is shut
//!   here where its name doesn't say so (`Plan::unread`, `Plan::trusted`);
//! - a repository made or moved into the folder during the run isn't in the
//!   list;
//! - a host opens the hosts under it too, and secrets reach the program as
//!   well as its commands.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use super::agy::{Install, FORBIDDEN_PREFIXES};
use super::envelope::{root_at, Envelope, Network, NEVER_EDITED};
use super::folders::{
    agents_kept_in, checked, holds_folder, home, link_leads_to, look, Closed, Git, GIT_KEPT,
};

/// The agent file's name, and what `--agent` names.
pub const AGENT: &str = "hearthloom";

/// Places the sandbox leaves open to every command, shut for a run where
/// they exist: the system's shared temp folder, and the data of Homebrew's
/// services.
const SHARED: &[&str] = &["/private/tmp", "/opt/homebrew/var", "/usr/local/var"];

/// The same in the home folder: developer caches, which other programs run
/// from, and a folder Antigravity's sandbox opens by name.
const SHARED_AT_HOME: &[&str] = &[".cache", "Library/Caches", "memory"];

/// How long the look through a folder for repositories may take, and the
/// most entries one run is given rules for.
const SEARCH_WAIT: Duration = Duration::from_secs(20);
const MOST_ENTRIES: usize = 400;

/// The public top-level domains: what `open` is made of.
const PUBLIC_DOMAINS: &str = include_str!("public-domains.txt");

/// The run's own folders (agy_app.rs makes and removes them).
#[derive(Debug, Clone)]
pub struct RunDirs {
    /// Holds the rest.
    pub root: PathBuf,
    /// Antigravity's settings and the run's conversation.
    pub gemini: PathBuf,
    /// The hook, its key and its socket.
    pub hook: PathBuf,
    /// The empty folder the session starts in.
    pub empty: PathBuf,
    /// Its commands' temp folder.
    pub temp: PathBuf,
}

/// What a run is held to.
#[derive(Debug)]
pub struct Plan {
    /// The working folder, links resolved.
    pub folder: PathBuf,
    /// The write paths, links resolved.
    pub writes: Vec<PathBuf>,
    /// What stays shut to reading, and what git or a coding agent trusts
    /// where its name doesn't say so: what its own file tools are held to
    /// (`envelope::OwnFiles`).
    pub unread: Vec<PathBuf>,
    pub trusted: Vec<PathBuf>,
    /// `settings.json`.
    pub settings: Value,
    /// What its commands can't do here that the owner might expect, for the
    /// agent's test.
    pub notes: Vec<String>,
}

/// The agent file: its four tools. Never an MCP tool by name: a list that
/// names one Antigravity doesn't know is dropped whole, and every tool comes
/// back.
pub fn agent_file() -> String {
    format!(
        "---\nname: {AGENT}\ndescription: Works for Hearthloom, which decides every action.\n\
         tools:\n  - read_file\n  - edit_file\n  - write_file\n  - run_command\n---\n\
         You work in one folder, for one task, and Hearthloom decides every action you take.\n"
    )
}

/// `hooks.json`: `script` before every tool call, given `wait` (the owner may
/// take the whole of a run to answer).
pub fn hooks_file(script: &Path, wait: Duration) -> Value {
    json!({"hearthloom": {"PreToolUse": [{
        "matcher": "*",
        "hooks": [{"type": "command", "command": script.display().to_string(), "timeout": wait.as_secs()}],
    }]}})
}

/// What no run may open.
fn closed_to(data_home: &Path, install: &Install, run: &RunDirs) -> Result<Closed> {
    let mut folders = vec![
        (data_home.to_path_buf(), "Hearthloom's own data"),
        (run.root.clone(), "the files this run is held by"),
    ];
    if let Some(home) = home() {
        folders.push((home.join(".gemini"), "Antigravity's own settings"));
    }
    let folders: Vec<(&Path, &'static str)> = folders
        .iter()
        .map(|(p, what)| (p.as_path(), *what))
        .collect();
    Closed::new("Antigravity", &folders, &install.dir)
}

/// The rules being made.
#[derive(Default)]
struct Rules {
    allow: Vec<String>,
    deny: BTreeSet<String>,
    notes: Vec<String>,
    unread: Vec<PathBuf>,
    trusted: Vec<PathBuf>,
}

fn rule(what: &str, path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .filter(|p| !p.contains(['*', '?', '[', ']', '(', ')', ',', '\n', '\r']))
        .ok_or_else(|| {
            anyhow!(
                "{} has a character in its path that Antigravity's rules can't name (* ? [ ] ( ) \
                 or a comma). Rename it, or choose another folder",
                path.display()
            )
        })?;
    Ok(format!("{what}({text})"))
}

impl Rules {
    fn open(&mut self, path: &Path, write: bool) -> Result<()> {
        self.allow.push(rule("read_file", path)?);
        if write {
            self.allow.push(rule("write_file", path)?);
        }
        Ok(())
    }

    fn shut(&mut self, path: &Path, read_too: bool) -> Result<()> {
        self.deny.insert(rule("write_file", path)?);
        if read_too {
            self.deny.insert(rule("read_file", path)?);
            self.unread.push(path.to_path_buf());
        }
        Ok(())
    }

    /// Shut what git or a coding agent trusts, where its name doesn't say so.
    fn keep(&mut self, path: &Path) -> Result<()> {
        self.trusted.push(path.to_path_buf());
        self.shut(path, false)
    }

    /// Shut a link in `root`, and where it leads: the sandbox judges a file by
    /// where it really is. A `.env` (`read_too`) may be changed by the file
    /// tools, as any file, but never read.
    fn shut_link(&mut self, path: &Path, root: &Path, read_too: bool) -> Result<()> {
        self.shut(path, read_too)?;
        let real = link_leads_to(path, root)?;
        match read_too {
            true => self.shut(&real, true),
            false => self.keep(&real),
        }
    }

    /// A folder commands may write, less what they may not touch in it:
    /// right inside it whether it is there yet or not, and every one found
    /// deeper.
    fn folder(&mut self, root: &Path) -> Result<()> {
        self.open(root, true)?;
        for part in GIT_KEPT {
            self.shut(&root.join(".git").join(part), false)?;
        }
        for name in NEVER_EDITED.iter().filter(|n| **n != ".git") {
            self.shut(&root.join(name), false)?;
        }
        self.shut(&root.join(".env"), true)?;
        let found = inside(root).ok_or_else(|| {
            anyhow!(
                "Hearthloom couldn't look through {} for git repositories in time, and a run must \
                 not reach their hooks. Choose a smaller folder",
                root.display()
            )
        })?;
        if found.len() > MOST_ENTRIES {
            bail!(
                "{} holds more than {MOST_ENTRIES} git repositories, .env files and agents' \
                 folders, too many to keep a run out of. Choose a smaller folder",
                root.display()
            );
        }
        for (kind, path) in found {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            match kind {
                'd' if name == ".git" => {
                    for part in GIT_KEPT {
                        self.shut(&path.join(part), false)?;
                    }
                }
                'l' => self.shut_link(&path, root, name == ".env")?,
                _ => self.shut(&path, name == ".env")?,
            }
        }
        // a `.git` that names another folder: git would need that one open
        match look(root, &[]) {
            Some((_, Git::None | Git::Own)) => {}
            Some(_) => self.notes.push(format!(
                "Git won't work in {}: its .git leads to a repository somewhere else, which \
                 commands can't reach. Use the repository itself as the working folder, not a \
                 worktree or a submodule.",
                root.display()
            )),
            None => bail!(
                "Hearthloom can't tell what {} is",
                root.join(".git").display()
            ),
        }
        Ok(())
    }
}

/// What in `root`, however deep and in any case, git or a coding agent
/// trusts, and every `.env`: each with its kind, `d` a folder, `l` a link,
/// `f` anything else. Of a `.git` folder, its links too. Inside a coding
/// agent's folder, which is shut whole, only the `.env`s: those are shut to
/// reading as well. None when the look didn't finish. In a child process.
fn inside(root: &Path) -> Option<Vec<(char, PathBuf)>> {
    const SEARCH: &str = r#"[ -e "$1" ] || [ -L "$1" ] || exit 0
cd -P -- "$1" || exit 3
here=$(pwd -P) kept=$2
shift 2
find . \( ! \( "$@" \) -o -exec /bin/sh -c '
here=$1 kept=$2; shift 2
for f; do
  k=f; [ -d "$f" ] && k=d; [ -L "$f" ] && k=l
  printf "%s%s/%s\0" "$k" "$here" "${f#./}"
  [ "$k" = d ] || continue
  for n in $kept; do
    [ -L "$f/$n" ] && printf "l%s/%s/%s\0" "$here" "${f#./}" "$n"
  done
done
exit 0' sh "$here" "$kept" {} + \) \( -iname .git -o -iname .env \) -prune 2>/dev/null
# a folder this account can't open (find says so and goes on) is one the
# run, as the same account, can't write either
[ $? -le 1 ]"#;
    let any = |test: &str, of: Vec<String>| {
        let each = of.into_iter().flat_map(|n| ["-o".into(), test.into(), n]);
        ["(".to_string()]
            .into_iter()
            .chain(each.skip(1))
            .chain([")".to_string()])
            .collect::<Vec<_>>()
    };
    let named = NEVER_EDITED.iter().map(|n| n.to_string()).collect();
    let folders = NEVER_EDITED.iter().filter(|n| **n != ".git");
    let inside_one = folders.map(|n| format!("*/{n}/*")).collect();
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", SEARCH, "sh"])
        .arg(root)
        .arg(GIT_KEPT.join(" "))
        .args(["-iname", ".env", "-o", "("])
        .args(any("-iname", named))
        .arg("!")
        .args(any("-ipath", inside_one))
        .arg(")")
        .env_clear()
        .envs(crate::child_env::inherited());
    let out = crate::child_env::run_within(command, None, SEARCH_WAIT)
        .ok()
        .filter(|out| out.status.success())?;
    String::from_utf8(out.stdout)
        .ok()?
        .split_terminator('\0')
        .map(|entry| {
            let mut chars = entry.chars();
            let kind = chars.next()?;
            Some((kind, PathBuf::from(chars.as_str())))
        })
        .collect()
}

/// The hosts commands may reach, as rules. A host opens the hosts under it
/// too, so `*.example.com` and `example.com` are the same rule here.
fn network(env: &Envelope) -> Vec<String> {
    match env.network {
        Network::None => Vec::new(),
        Network::Allowlist => env
            .hosts
            .iter()
            .map(|h| format!("read_url({})", h.trim_start_matches("*.")))
            .collect(),
        Network::Open => PUBLIC_DOMAINS
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|domain| format!("read_url({domain})"))
            .collect(),
    }
}

/// The settings for one run, or why it can't start. Blocking (folders are
/// looked at in child processes): call it off the runtime.
pub fn plan(
    env: &Envelope,
    folder: &Path,
    data_home: &Path,
    install: &Install,
    run: &RunDirs,
) -> Result<Plan> {
    plan_for(home().as_deref(), env, folder, data_home, install, run)
}

/// The same for an owner whose home folder this is.
pub(super) fn plan_for(
    home: Option<&Path>,
    env: &Envelope,
    folder: &Path,
    data_home: &Path,
    install: &Install,
    run: &RunDirs,
) -> Result<Plan> {
    if let Some(name) = env
        .secrets
        .iter()
        .find(|name| FORBIDDEN_PREFIXES.iter().any(|p| name.starts_with(p)))
    {
        bail!(
            "the run secret {name} would steer Antigravity itself (names that begin with {}). Save \
             it under another name",
            FORBIDDEN_PREFIXES.join(", ")
        );
    }
    let closed = closed_to(data_home, install, run)?;
    let folder = checked(folder, "the working folder", &closed)?;
    if let Some(why) = holds_folder(env, &folder) {
        bail!("{why}");
    }
    let mut writes = Vec::new();
    for path in &env.write_paths {
        let path = super::expand_home(path);
        let real = checked(&path, "the writable path", &closed)?;
        let trusted = real.components().any(|c| {
            let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
            NEVER_EDITED.contains(&name.as_str())
        });
        if trusted {
            bail!(
                "the writable path {} is one git or a coding agent trusts (.git, .codex, .claude \
                 and the like), which no run changes",
                path.display()
            );
        }
        writes.push(real);
    }
    let mut rules = Rules::default();
    for root in std::iter::once(&folder).chain(&writes) {
        rules.folder(root)?;
    }
    rules.open(&run.temp, true)?;
    if let Some(home) = home {
        let (settings, notes) = super::codex_profile::git_settings(home, &closed);
        // one that lies in a folder of the run is written otherwise
        for path in settings {
            rules.open(&path, false)?;
            rules.keep(&path)?;
        }
        rules.notes.extend(notes);
        let roots: Vec<&Path> = std::iter::once(&folder)
            .chain(&writes)
            .map(PathBuf::as_path)
            .collect();
        for path in agents_kept_in(home, &roots) {
            rules.keep(&path)?;
        }
    }
    // where Apple's git and compilers are found: without it each one looks
    // for itself first, which takes seconds
    let found = std::env::temp_dir().join("xcrun_db");
    if let Some(found) = std::fs::canonicalize(found).ok().filter(|f| f.is_file()) {
        rules.open(&found, false)?;
    }
    rules.shut(&run.empty, false)?;
    rules.shut(&run.hook, true)?;
    rules.shut(&run.gemini, true)?;
    let data =
        root_at(data_home).ok_or_else(|| anyhow!("Hearthloom can't tell where its data is"))?;
    for path in [data_home, &data] {
        rules.shut(path, true)?;
    }
    let shared = SHARED.iter().map(PathBuf::from).chain(
        home.into_iter()
            .flat_map(|h| SHARED_AT_HOME.iter().map(move |d| h.join(d))),
    );
    for place in shared {
        // one that holds a folder the run was given stays as it is: the
        // rule would shut that too
        let used = std::iter::once(&folder)
            .chain(&writes)
            .chain([&run.root])
            .any(|p| p.starts_with(&place));
        if !used {
            rules.shut(&place, true)?;
        } else {
            rules.notes.push(format!(
                "{} holds a folder this agent works in, so commands can write elsewhere in it too.",
                place.display()
            ));
        }
    }
    rules.allow.extend(network(env));
    Ok(Plan {
        folder,
        writes,
        unread: rules.unread,
        trusted: rules.trusted,
        settings: json!({
            "agentMode": "",
            "toolPermission": "strict",
            "enableTerminalSandbox": true,
            "permissions": {"allow": rules.allow, "ask": [], "deny": rules.deny},
        }),
        notes: rules.notes,
    })
}
