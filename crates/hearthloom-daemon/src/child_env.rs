//! What a program the daemon starts may see of the daemon's environment
//! (0.5.84).
//!
//! The daemon loads its sealed secrets into its own environment (core
//! config.rs `apply_dotenv`): the AI provider's key, the Gmail app
//! password, every agent's key and token, and on a hosted node the
//! provisioner's and the sign-in issuer's secrets. A child process
//! inherits all of it unless told otherwise. Until 0.5.84 an agent run
//! (and every command it ran) and an ember program under the supervisor
//! did: an ember could read the secrets that sign the owner in, which made
//! its key's limits moot, and `claude -p` billed an API key it found there
//! instead of the owner's subscription. So a program started for an agent
//! or an ember starts from an EMPTY environment plus this allowlist, and
//! is handed what it needs (its URL, its key file) explicitly.

/// What a child may inherit: where programs and the user's home are, who
/// the user is, the locale and the clock. None of it is a secret.
/// `SSH_AUTH_SOCK` is a socket path, not a key: an agent's `git` over ssh
/// works as it did.
const INHERITED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TERM",
    "TZ",
    "LANG",
    "SSH_AUTH_SOCK",
];

fn allowed(name: &str) -> bool {
    INHERITED.contains(&name) || name.starts_with("LC_")
}

fn filter(vars: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    vars.into_iter().filter(|(k, _)| allowed(k)).collect()
}

/// The daemon's environment, cut down to what a child may see. Use as
/// `.env_clear().envs(child_env::inherited())`.
pub fn inherited() -> Vec<(String, String)> {
    filter(
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
    )
}

/// A RUN IS A SESSION OF ITS OWN: the process an agent's run starts (a
/// procedure's sandbox or script, Claude Code) begins a new session
/// (`setsid`), which makes it the leader of a new process group whose id is
/// its pid — the group `kill_group` signals, and everything the run starts
/// stays in it unless it leaves — and leaves it without a controlling
/// terminal, so nothing the run starts can push input into the terminal the
/// daemon was started from.
pub fn own_session(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    // SAFETY: runs in the child between fork and exec; `setsid` is
    // async-signal-safe and touches nothing of the parent's
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// Stop a run and everything it started (the process group it leads, from
/// `own_session`). Only ever for a process started with `own_session`: any
/// other shares the daemon's group.
///
/// NEVER A GROUP WHOSE LEADER WAS REAPED: once the run's process has been
/// waited on, its pid is free — the group may be gone too, and the id taken
/// by another process's group — so nothing here signals it unless that
/// process is still this daemon's child, running or ended and not yet waited
/// on (`unreaped_child`). Then its pid, and with it its group's id, can name
/// nothing else (a group's id is its creator's pid). Callers signal the
/// group BEFORE they wait (`ended_unreaped` tells a run ended without
/// waiting on it), and the caller holding the child is the only one that
/// waits on it.
pub fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0) {
        if !unreaped_child(pid) {
            return;
        }
        // SAFETY: a plain signal to the group this run leads, whose leader
        // is still this process's child (so the id is still the run's)
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Is `pid` a child of this process that hasn't been waited on — running,
/// or ended and a zombie? Asked without waiting on it (`WNOWAIT`): nothing
/// is reaped. An error (it isn't a child, or was reaped already) is a no.
#[cfg(unix)]
fn unreaped_child(pid: i32) -> bool {
    waitid_no_reap(pid).is_ok()
}

/// `waitid` on child `pid`, never blocking and never reaping: Ok(true) when
/// it has ended (a zombie now), Ok(false) while it runs.
#[cfg(unix)]
fn waitid_no_reap(pid: i32) -> std::io::Result<bool> {
    // SAFETY: a zeroed siginfo_t is valid; waitid only writes into it
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: asks about one child, without waiting (WNOHANG) or reaping
    // (WNOWAIT)
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // with WNOHANG and nothing ended, the pid it reports stays zero
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: si_pid is set for a child's state change, zero otherwise
    let ended = unsafe { info.si_pid() } != 0;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let ended = info.si_pid != 0;
    Ok(ended)
}

/// HAS A RUN'S PROCESS ENDED — told WITHOUT waiting on it: it stays a zombie,
/// holding its pid and its group's id, so `kill_group` can still end what it
/// left behind in its group; then the caller waits on it (reaping it) and
/// signals that group no more. An error when it isn't a child here to ask
/// about.
pub fn ended_unreaped(pid: Option<u32>) -> std::io::Result<bool> {
    let pid = pid
        .and_then(|p| i32::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| std::io::Error::other("the run's process has no pid"))?;
    #[cfg(unix)]
    return waitid_no_reap(pid);
    #[cfg(not(unix))]
    {
        let _ = pid;
        Err(std::io::Error::other("can't ask without waiting here"))
    }
}

/// Why `run_within` gave no output.
#[derive(Debug, PartialEq)]
pub enum Unfinished {
    /// It didn't finish in time: it was killed and is never waited on.
    Stalled,
    /// It couldn't be started, or waited on.
    Failed(String),
}

impl std::fmt::Display for Unfinished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unfinished::Stalled => f.write_str("didn't finish in time"),
            Unfinished::Failed(why) => f.write_str(why),
        }
    }
}

/// RUN A PROGRAM TO ITS END WITHIN `wait` — never on a thread that can be
/// held: something it reads may be a mount that stopped answering (a
/// stalled NFS export, a dead FUSE daemon), and a process stuck there
/// can't even be killed. Its output is read on threads of their own; one
/// still running at the deadline is killed and never waited on (the
/// `virtual_source::mount_alive` pattern). Callers clear its environment
/// (`.env_clear().envs(inherited())`) and bound what it prints.
pub fn run_within(
    mut command: std::process::Command,
    stdin: Option<Vec<u8>>,
    wait: std::time::Duration,
) -> Result<std::process::Output, Unfinished> {
    use std::io::{Read, Write};
    let mut child = command
        .stdin(if stdin.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| Unfinished::Failed(format!("couldn't start ({e})")))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // written on its own thread: the program answers while it reads
        std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    fn reader<R: Read + Send + 'static>(stream: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = std::sync::mpsc::channel();
        if let Some(mut stream) = stream {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = stream.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
        }
        rx
    }
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let deadline = std::time::Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            Ok(None) => {
                let _ = child.kill();
                return Err(Unfinished::Stalled);
            }
            Err(e) => {
                let _ = child.kill();
                return Err(Unfinished::Failed(e.to_string()));
            }
        }
    };
    // what it left behind may still hold its output open: read only a
    // moment past its end
    let rest = std::time::Duration::from_secs(2);
    Ok(std::process::Output {
        status,
        stdout: out.recv_timeout(rest).unwrap_or_default(),
        stderr: err.recv_timeout(rest).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secrets_never_reach_a_child() {
        let parent = [
            ("PATH", "/usr/bin"),
            ("HOME", "/Users/x"),
            ("LC_CTYPE", "UTF-8"),
            ("ANTHROPIC_API_KEY", "sk-ant-…"),
            ("GMAIL_IMAP_PASSWORD", "app password"),
            ("HEARTHLOOM_MAIL_1A2B3C4D_PASSWORD", "app password"),
            ("HEARTHLOOM_AGENT_AG1_KEY", "hl_…"),
            ("HEARTHLOOM_PROVISIONER_SECRET", "…"),
            ("HEARTHLOOM_TRUSTED_ISSUER_SECRET", "…"),
            ("HEARTHLOOM_MASTER_KEY", "…"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "…"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let kept: Vec<String> = filter(parent).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kept, ["PATH", "HOME", "LC_CTYPE"]);
    }

    /// A run, as the bridges start one (a session of its own), that starts
    /// a background process in its group with its output closed, prints
    /// that process's pid and exits. (the run, the background pid)
    #[cfg(unix)]
    async fn run_leaving_a_child() -> (tokio::process::Child, i32) {
        use tokio::io::AsyncBufReadExt;
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", "sleep 30 >/dev/null 2>&1 &\necho $!"])
            .env_clear()
            .envs(inherited())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true);
        own_session(&mut command);
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        tokio::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .await
            .unwrap();
        (child, line.trim().parse().unwrap())
    }

    /// Is process `pid` there and not a zombie? (`ps` says; signal 0 alone
    /// can't tell a zombie, which a reaped-later process stays for a moment)
    #[cfg(unix)]
    fn running(pid: i32) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        out.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    }

    #[cfg(unix)]
    async fn gone(pid: i32) -> bool {
        for _ in 0..40 {
            if !running(pid) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        false
    }

    /// A GROUP IS NEVER SIGNALLED ONCE ITS LEADER WAS WAITED ON: its pid is
    /// free then, and the id could name another process's group — so
    /// `kill_group` sends nothing, even while (as here) something of the run
    /// is still in it. Before its leader is waited on — ended, a zombie,
    /// which `ended_unreaped` tells without reaping — the group is the run's
    /// and is ended.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_a_group_is_signalled_only_while_its_leader_is_unreaped() {
        // waited on first: nothing is signalled
        let (mut run, left) = run_leaving_a_child().await;
        let leader = run.id();
        run.wait().await.unwrap();
        kill_group(leader);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let survived = running(left);
        // SAFETY: the test's own leftover process
        unsafe { libc::kill(left, libc::SIGKILL) };
        assert!(survived, "a group whose leader was reaped was signalled");

        // ended but not waited on: the group is still the run's, and ends
        let (mut run, left) = run_leaving_a_child().await;
        let leader = run.id();
        let mut ended = false;
        for _ in 0..100 {
            if ended_unreaped(leader).unwrap() {
                ended = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(ended, "the run ended");
        assert!(ended_unreaped(leader).unwrap(), "asking reaped nothing");
        kill_group(leader);
        let ended_too = gone(left).await;
        run.wait().await.unwrap();
        assert!(
            ended_unreaped(leader).is_err(),
            "waited on, it is no child to ask about"
        );
        if !ended_too {
            // SAFETY: the test's own leftover process
            unsafe { libc::kill(left, libc::SIGKILL) };
        }
        assert!(ended_too, "what the run left in its group outlived it");
    }

    /// Every program started for an agent or an ember clears what it
    /// inherits; a new spawn in these files must too.
    #[test]
    fn test_agent_and_ember_programs_start_clean() {
        for (file, src) in [
            ("sidecar.rs", include_str!("sidecar.rs")),
            (
                "agents/claude_code.rs",
                include_str!("agents/claude_code.rs"),
            ),
            (
                "agents/claude_pool.rs",
                include_str!("agents/claude_pool.rs"),
            ),
            ("mail_triage.rs", include_str!("mail_triage.rs")),
            // a standing order's procedure, and the git it is read with
            ("agents/procedure.rs", include_str!("agents/procedure.rs")),
            // the read of a working folder's settings
            ("agents/envelope.rs", include_str!("agents/envelope.rs")),
        ] {
            let starts = src.matches("Command::new(").count();
            let clears = src.matches(".env_clear()").count();
            assert!(
                starts > 0,
                "{file} starts no program any more: update this test"
            );
            assert!(
                clears >= starts,
                "{file}: every Command::new must .env_clear() and add child_env::inherited()"
            );
        }
    }
}
