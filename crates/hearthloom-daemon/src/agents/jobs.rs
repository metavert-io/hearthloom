//! WHERE A JOB STANDS, AND WHY: one history of a job an agent was given,
//! made from what the store holds of it — its row, the approvals asked for
//! it, its checks, its agent's stop, the node it runs on. No state of its
//! own, and it changes nothing.
//!
//! What is known is said as known; what is only likely says "likely" —
//! "waiting for your OK" is a fact, "its computer may be off" is a guess.
//!
//! Two readers: the owner's Ask (`jobs`, coordinator.rs) and an agent or
//! connected app that may see agents and their jobs (`looks.rs`). They get
//! the same history; what differs is which words may be shown beside it,
//! decided by the caller.

use std::collections::HashMap;

use anyhow::Result;
use hearthloom_core::store::{run_end, AgentRow, AgentTaskRow, RunEnd, TaskChecks, DECLINED_WHY};
use serde_json::Value;

use super::orders::{Host, Hosts};
use crate::AppState;

/// How many jobs one look goes through, newest first.
pub const LOOK_BACK: usize = 300;

/// The states a caller can narrow by.
pub const STATES: &[&str] = &["going", "waiting", "finished", "failed"];

/// Why a job stands where it does, as Hearthloom itself wrote it — fixed
/// words of its own, never an agent's.
const OWN_WORDS: &[&str] = &[
    hearthloom_core::store::STOPPED_WHY,
    "cancelled by you",
    DECLINED_WHY,
    "no result arrived in time",
];

/// WHY A JOB WAITS OR WAS REFUSED, IN FIXED WORDS: what Hearthloom wrote on
/// it, by a phrase in it. What it wrote can name an account, a budget in
/// dollars, a folder or another agent, so only the owner reads it whole
/// (`Reader::Owner`); one matched by no phrase is not explained to anyone
/// else.
const REASONS: &[(&str, &str)] = &[
    (
        "has used its monthly budget",
        "its agent has reached the budget the owner set for it",
    ),
    (
        "no Claude account is turned on",
        "no AI account is set up for its agent",
    ),
    (
        "account is at its limit",
        "its AI account is at its limit for now",
    ),
    (
        "reached its usage limit",
        "its AI account is at its limit for now",
    ),
    (
        "for nodes to upgrade",
        "another of the owner's computers needs a newer Hearthloom first",
    ),
    (
        "fetch task to finish",
        "it waits for another job to bring back what it needs",
    ),
    (
        "the procedure's approved commit can't be run",
        "the script the owner approved can't be read",
    ),
    ("is stopped", "its agent is stopped"),
    (
        "can't be given this now",
        "its agent may no longer be given it",
    ),
    ("is a connected app", "a connected app is given no work"),
    (
        "your agent settings don't allow",
        "the owner's rules don't allow it",
    ),
];

/// Who reads where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The owner: Hearthloom's reasons as it wrote them.
    Owner,
    /// One that may read what this job said: a guess is made from it
    /// (never quoted).
    ItsWords,
    /// Any other: fixed words only.
    Status,
}

/// What an agent's failure usually comes to, by a word in it. Only ever
/// said as likely.
const LIKELY: &[(&[&str], &str)] = &[
    (
        &[
            "rate limit",
            "usage limit",
            "quota",
            "credit balance",
            "429",
        ],
        "its AI account ran out of allowance",
    ),
    (
        &["timed out", "timeout", "time limit"],
        "it ran out of time",
    ),
    (
        &[
            "not logged in",
            "unauthorized",
            "401",
            "invalid api key",
            "authentication",
        ],
        "its account isn't signed in",
    ),
    (
        &["no such file", "command not found", "not installed"],
        "something it needs isn't on its computer",
    ),
];

/// One job with what stands beside it, read once.
pub struct Job {
    pub task: AgentTaskRow,
    pub agent: Option<AgentRow>,
    pub host: Host,
    approvals: Vec<Value>,
    pub started: Option<String>,
    pub finished: Option<String>,
    checks: TaskChecks,
    stopped: bool,
}

/// Where it stands: one word, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stands {
    /// `going` | `waiting` | `finished` | `failed` (what `STATES` narrows by).
    pub state: &'static str,
    pub says: String,
    pub why: Option<String>,
    /// The why is a guess.
    pub likely: bool,
}

/// The jobs one look reads, newest first, and one more when there are older
/// ones. `sensitive`: include jobs born of a vault-open ask.
fn all(state: &AppState, sensitive: bool) -> Result<Vec<AgentTaskRow>> {
    state.store.agent_tasks(LOOK_BACK + 1, sensitive)
}

/// Every agent by id, one look for a whole listing.
pub fn agents_by_id(state: &AppState) -> HashMap<String, (AgentRow, String)> {
    super::all_agents(state)
        .into_iter()
        .map(|(a, node)| (a.id.clone(), (a, node)))
        .collect()
}

impl Job {
    pub fn of(
        state: &AppState,
        hosts: &Hosts,
        agents: &HashMap<String, (AgentRow, String)>,
        task: AgentTaskRow,
    ) -> Result<Self> {
        let id = task.agent_id.clone().unwrap_or_default();
        let (started, finished) = state.store.agent_task_times(&task.id)?;
        Ok(Job {
            agent: agents.get(&id).map(|(a, _)| a.clone()),
            host: hosts.of(state, &id),
            approvals: state.store.task_approvals(&task.id)?,
            checks: state.store.task_checks(&task.id)?,
            stopped: !id.is_empty() && state.store.agent_stopped(&id),
            started,
            finished,
            task,
        })
    }

    pub fn agent_name(&self) -> String {
        self.agent
            .as_ref()
            .map(|a| super::coordinator::line(&a.name, 60))
            .unwrap_or_else(|| "no agent yet".into())
    }

    /// How it ended; None while it hasn't.
    pub fn end(&self) -> Option<RunEnd> {
        run_end(
            &self.task.status,
            self.task.result.as_deref(),
            self.task.error.as_deref(),
            self.checks.verdict(),
        )
    }

    /// Is it being worked on, rather than waiting?
    pub fn going(&self) -> bool {
        self.stands(Reader::Status).state == "going"
    }

    pub fn waits_for_ok(&self) -> bool {
        self.end().is_none() && self.pending().is_some()
    }

    /// How many of its checks were answered yes, and how many there are.
    pub fn checks_passed(&self) -> (usize, usize) {
        let yes = |i: usize| {
            self.checks
                .results
                .iter()
                .any(|r| r.index == i && r.passed == Some(true))
        };
        let of = self.checks.checks.len();
        ((0..of).filter(|i| yes(*i)).count(), of)
    }

    /// WHERE IT STANDS AS ONE SHORT SENTENCE to the owner: `stands`, and why.
    pub fn sentence(&self) -> String {
        if let Some(asked) = self.pending().filter(|_| self.waits_for_ok()) {
            return if asked["kind"] == "tool" {
                "Waiting for your OK on one of its steps.".into()
            } else {
                "Waiting for your OK before it starts.".into()
            };
        }
        let Stands {
            says, why, likely, ..
        } = self.stands(Reader::Owner);
        // what it waits for that only the runner names: in plain words
        let plain = |why: String| {
            let why = match why.starts_with("for ") {
                true => Self::reason(&why, Reader::Status).unwrap_or(why),
                false => why,
            };
            why.replace("another job", "another task")
                .replace("another of the owner's", "another of your")
        };
        let text = match (self.task.status.as_str(), why.map(plain)) {
            // who ended it says that it ended
            ("cancelled", Some(why)) if why == "cancelled by you" || why == DECLINED_WHY => why,
            ("refused", Some(why)) => format!("it never ran: {why}"),
            ("done", Some(why)) => format!("ended, but {why}"),
            (_, Some(why)) if likely => format!("{says}. Probably {why}"),
            (_, Some(why)) => format!("{says}: {why}"),
            (_, None) => says,
        };
        let text = hearthloom_core::unseen::reveal(text.trim_end_matches('.')).into_owned();
        let mut letters = text.chars();
        let first: String = letters
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .collect();
        format!("{first}{}.", letters.as_str())
    }

    fn pending(&self) -> Option<&Value> {
        self.approvals.iter().find(|a| a["status"] == "pending")
    }

    /// Why Hearthloom held or refused it, as this reader may read it.
    fn reason(raw: &str, reader: Reader) -> Option<String> {
        if reader == Reader::Owner {
            return Some(super::coordinator::line(raw, 200));
        }
        REASONS
            .iter()
            .find(|(phrase, _)| raw.contains(phrase))
            .map(|(_, says)| says.to_string())
    }

    /// WHERE IT STANDS, as this reader may be told it.
    pub fn stands(&self, reader: Reader) -> Stands {
        let known = |state, says: &str, why: Option<String>| Stands {
            state,
            says: says.into(),
            why,
            likely: false,
        };
        let likely = |state, says: &str, why: String| Stands {
            state,
            says: says.into(),
            why: Some(why),
            likely: true,
        };
        let task = &self.task;
        // the bridges' own note on a job that can't start yet
        let held = task
            .error
            .as_deref()
            .and_then(|e| e.strip_prefix("waiting: "))
            .map(|e| Self::reason(e, reader));
        let away = match &self.host {
            Host::Elsewhere {
                node, alive: false, ..
            } => Some(format!(
                "{} hasn't been heard from lately, so it may be off",
                super::coordinator::line(node, 60)
            )),
            Host::Gone => Some("no computer that Hearthloom knows of runs this agent".into()),
            _ => None,
        };
        match task.status.as_str() {
            "proposed" | "queued" | "running" if self.pending().is_some() => {
                let tool = self.pending().is_some_and(|a| a["kind"] == "tool");
                known(
                    "waiting",
                    "waiting for the owner's OK",
                    Some(if tool {
                        "it asked to do something the owner decides on".into()
                    } else {
                        "the owner hasn't approved it yet".into()
                    }),
                )
            }
            "proposed" | "queued" if self.stopped => known(
                "waiting",
                "not started",
                Some("its agent is stopped".into()),
            ),
            "proposed" | "queued" if held.is_some() => {
                known("waiting", "not started", held.flatten())
            }
            "proposed" if task.agent_id.is_none() => known(
                "waiting",
                "not started",
                Some("no agent was chosen for it".into()),
            ),
            "proposed" if task.chain_from.is_some() => known(
                "waiting",
                "not started",
                Some("it waits for another job to bring back what it needs".into()),
            ),
            "proposed" | "queued" => match (&self.host, away) {
                (Host::Disabled(_), _) => known(
                    "waiting",
                    "not started",
                    Some("its agent is switched off".into()),
                ),
                (Host::Leaving(_), _) => known(
                    "waiting",
                    "not started",
                    Some("its agent is being moved to another computer".into()),
                ),
                (_, Some(away)) => likely("waiting", "not started", away),
                _ => known("waiting", "queued: it starts when its agent is free", None),
            },
            "running" => match away {
                Some(away) => likely("going", "was running when last heard of", away),
                None => known("going", "running", None),
            },
            "done" => match (says_not_done(task.result.as_deref()), self.checks.verdict()) {
                (true, _) => known(
                    "failed",
                    "ended, not done",
                    Some("the agent says it isn't done".into()),
                ),
                (_, Some("failed")) => {
                    known("failed", "ended, but a check of its result failed", None)
                }
                (_, Some("waiting")) => known(
                    "finished",
                    "finished; its result hasn't been checked yet",
                    None,
                ),
                (_, Some("unknown")) => {
                    known("finished", "finished; its result couldn't be checked", None)
                }
                (_, Some(_)) => known("finished", "finished, and its checks passed", None),
                (_, None) => known("finished", "finished", None),
            },
            "refused" => known(
                "failed",
                "refused: it never ran",
                task.error.as_deref().and_then(|e| Self::reason(e, reader)),
            ),
            "cancelled" => known(
                "failed",
                "cancelled",
                task.error
                    .as_deref()
                    .filter(|e| OWN_WORDS.contains(e))
                    .map(String::from),
            ),
            "failed" => {
                let said = task.error.as_deref().unwrap_or("");
                if OWN_WORDS.contains(&said) {
                    return known("failed", "failed", Some(said.into()));
                }
                let low = said.to_lowercase();
                match LIKELY
                    .iter()
                    .find(|(words, _)| words.iter().any(|w| low.contains(w)))
                    .filter(|_| reader != Reader::Status)
                {
                    Some((_, why)) => likely("failed", "failed", (*why).into()),
                    None => known("failed", "failed", None),
                }
            }
            other => known(
                "waiting",
                &format!(
                    "in a state this Hearthloom doesn't know ({})",
                    super::coordinator::line(other, 30)
                ),
                None,
            ),
        }
    }

    /// What happened to it, oldest first, with when: asked for, approved,
    /// started, ended. Never what an approval was about — that can quote.
    pub fn history(&self) -> Vec<String> {
        let mut out = vec![format!("asked for {}", self.task.created_at)];
        for a in &self.approvals {
            let what = if a["kind"] == "tool" {
                "one of its actions"
            } else {
                "the job"
            };
            let by = match a["decided_by"].as_str() {
                Some(by) if by.starts_with("human:") => "by the owner",
                Some(_) => "by the owner's rules",
                None => "",
            };
            let at = a["decided_at"]
                .as_str()
                .or_else(|| a["created_at"].as_str())
                .unwrap_or("");
            out.push(match a["status"].as_str() {
                Some("pending") => format!("waiting for the owner's OK on {what} since {at}"),
                Some("denied") => format!("{what} refused {by} {at}"),
                Some(_) => format!("{what} approved {by} {at}"),
                None => continue,
            });
        }
        match (&self.started, self.task.status.as_str()) {
            (Some(at), _) => out.push(format!("started {at}")),
            (None, "refused" | "cancelled") => out.push("never started".into()),
            _ => {}
        }
        if let Some(at) = &self.finished {
            out.push(format!("ended {at}"));
        }
        out.iter().map(|l| l.replace("  ", " ")).collect()
    }

    /// The first line: which agent, where it runs, where the job stands and
    /// why.
    pub fn head(&self, state: &AppState, reader: Reader) -> String {
        let stands = self.stands(reader);
        let why = match (&stands.why, stands.likely) {
            (Some(why), true) => format!(" (likely: {why})"),
            (Some(why), false) => format!(" ({why})"),
            _ => String::new(),
        };
        format!(
            "{} | {} | {} {} | {}{why}",
            self.task.id,
            self.task.created_at.get(..16).unwrap_or(""),
            self.agent_name(),
            super::coordinator::where_it_runs(state, &self.host),
            stands.says,
        )
    }
}

/// Does what the agent said begin with NOT DONE?
fn says_not_done(result: Option<&str>) -> bool {
    hearthloom_core::store::says_done(result) == Some(false)
}

/// HOW FRESH THIS IS: this computer's own rows are live; what another one
/// did is as it was when that one was last heard from. Names the others
/// only with `named`.
pub fn freshness(state: &AppState, named: bool) -> String {
    let here = super::node_id(state);
    let now = chrono::Utc::now();
    let mut others = Vec::new();
    for node in state.store.nodes().unwrap_or_default() {
        if node["node_id"].as_str() == Some(here.as_str()) {
            continue;
        }
        let ago = node["last_seen"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| match now.signed_duration_since(t).num_minutes() {
                m if m < 2 => "just now".to_string(),
                m if m < 120 => format!("{m} minutes ago"),
                m if m < 48 * 60 => format!("{} hours ago", m / 60),
                m => format!("{} days ago", m / (24 * 60)),
            })
            .unwrap_or_else(|| "never".into());
        let name = if named {
            super::coordinator::line(node["name"].as_str().unwrap_or("another computer"), 60)
        } else {
            "another of the owner's computers".into()
        };
        others.push(format!("{name}, last heard from {ago}"));
    }
    let this = if named {
        format!("{} (this computer)", super::node_name(state))
    } else {
        "this computer".into()
    };
    if others.is_empty() {
        format!("Live, from {this}.")
    } else {
        format!(
            "Live from {this}; as last synced from {}.",
            others.join("; ")
        )
    }
}

/// `jobs {agent?, state?, id?}` for the owner's Ask: the same history, with
/// the owner's words and the memory each report is kept in (its id beside
/// it, so reading it taints the ask as any memory does).
pub fn for_owner(state: &AppState, args: &Value) -> Result<String> {
    let open = !state.store.vault_status().0;
    let hosts = Hosts::default();
    let agents = agents_by_id(state);
    let show = |job: &Job, whole: bool| -> Vec<String> {
        let mut lines = vec![format!(
            "- {} | \"{}\"",
            job.head(state, Reader::Owner),
            super::coordinator::line(&job.task.request, if whole { 1200 } else { 120 })
        )];
        if let Ok(Some(report)) = state.store.agent_task_report(&job.task.id) {
            lines[0].push_str(&format!(" | report {}", report.episode_id));
        }
        if whole {
            lines.extend(job.history().iter().map(|l| format!("  {l}")));
        }
        lines
    };
    if let Some(id) = args["id"].as_str().map(str::trim).filter(|i| !i.is_empty()) {
        let task = state
            .store
            .agent_task(id)?
            .filter(|t| open || !t.sensitive)
            .ok_or_else(|| anyhow::anyhow!("no job {id:?}"))?;
        let job = Job::of(state, &hosts, &agents, task)?;
        let mut lines = vec![freshness(state, true)];
        lines.extend(show(&job, true));
        return Ok(lines.join("\n"));
    }
    let (listed, more) = narrowed(state, &hosts, &agents, args, open, 15, |_| true)?;
    let mut lines = vec![freshness(state, true)];
    if listed.is_empty() {
        lines.push("no job matches".into());
    }
    lines.extend(listed.iter().flat_map(|j| show(j, false)));
    if more {
        lines.push(format!(
            "(the newest {}; there are older ones)",
            listed.len()
        ));
    }
    Ok(lines.join("\n"))
}

/// The newest jobs `args` asks for (`agent`: a name or id, `state`: one of
/// `STATES`), at most `most` — and whether there may be more: another that
/// fits, or jobs older than it goes through (`LOOK_BACK`). `listed`: may this
/// agent's be listed at all?
pub fn narrowed(
    state: &AppState,
    hosts: &Hosts,
    agents: &HashMap<String, (AgentRow, String)>,
    args: &Value,
    sensitive: bool,
    most: usize,
    listed: impl Fn(Option<&str>) -> bool,
) -> Result<(Vec<Job>, bool)> {
    let text = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let wanted = text("state");
    if let Some(w) = wanted.filter(|w| !STATES.contains(w)) {
        anyhow::bail!("state is one of {} (not {w:?})", STATES.join(", "));
    }
    let named = text("agent").map(str::to_lowercase);
    let mut out = Vec::new();
    let mut tasks = all(state, sensitive)?;
    let mut more = tasks.len() > LOOK_BACK;
    tasks.truncate(LOOK_BACK);
    for task in tasks {
        if !listed(task.agent_id.as_deref()) {
            continue;
        }
        if let Some(named) = &named {
            let id = task.agent_id.as_deref().unwrap_or("");
            let name = agents.get(id).map(|(a, _)| a.name.to_lowercase());
            if id != named && name.as_deref() != Some(named) {
                continue;
            }
        }
        let job = Job::of(state, hosts, agents, task)?;
        if wanted.is_none_or(|w| job.stands(Reader::Status).state == w) {
            if out.len() >= most {
                more = true;
                break;
            }
            out.push(job);
        }
    }
    Ok((out, more))
}
