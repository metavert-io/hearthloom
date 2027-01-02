//! A TO-DO HANDED TO AN AGENT (v85): the Desk's to-do list is where the
//! owner asks for work, and where it stays until it is done. The to-do's row
//! keeps what became of it (`tasks.handoff`); this module alone writes and
//! reads that.
//!
//! - WHO TAKES IT. An agent Hearthloom runs: nothing new runs, the hand-over
//!   makes an agent task and `hand_over` decides it exactly as any other —
//!   the agent's rules, its approvals, the daily limit. `ask`: Ask picks the
//!   agent. A CONNECTED APP (`pull`): Hearthloom never starts it, so the
//!   to-do waits until the app looks (the MCP `tasks` tool, mcp_tasks.rs)
//!   and the app says when it is done.
//! - WHOSE TURN IT IS (`side`). `agent` while someone else works on it; `me`
//!   as soon as it needs the owner: it failed, was refused, the agent says
//!   NOT DONE, or the owner is the one to judge it. An approval stays with
//!   the agent: "Needs your decision" shows it.
//! - WHO SAYS IT IS DONE (`done.decides`, chosen when it is handed over).
//!   `agent` (the default): the agent's own word closes it, and everything
//!   that shows it says so ("says it's done"). `file`: an acceptance check,
//!   the file is there (checks.rs). `me`: the owner answers. A run that
//!   ended is not a run that did it: every brief asks for DONE or NOT DONE
//!   first (`FINISH`), and NOT DONE hands it back.
//! - ONE NODE CLOSES IT: the one it was handed over on (`node`), on its
//!   runner's tick (`settle`), so two nodes never complete it twice. The
//!   memory it leaves names who did it and on whose word, and is an agent's
//!   unless the owner confirmed it. What the owner reopens stays open.
//!
//! The words handed over are the ones the owner saw and could edit in the
//! dialog, so they are the owner's words whoever wrote the to-do. Handed over
//! through MCP (`via`) nobody saw them: the task is tainted, so it waits for
//! the owner's OK whatever the agent's rules.
//!
//! THE TASK'S NOTE GOES ALONG (given_note.rs): its text into the job's brief
//! and nowhere else. A connected app, which has no job, is shown it as it
//! asks (`given_to`); the row names the note alone.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use hearthloom_core::recipe::Check;
use hearthloom_core::store::{
    Actor, AgentRow, AgentTaskRow, ContentLabel, DoneBy, HandedOver, TaskRow,
};
use hearthloom_core::time::now_utc;
use serde_json::{json, Value};

use super::given_note::{self, GiveNote, GivenNote, Going};
use crate::AppState;

/// The choice that isn't an agent: Ask picks one.
pub const ASK: &str = "ask";

/// The longest request a hand-over takes (what an agent task keeps of it).
const REQUEST_CHARS: usize = 4000;
/// The longest "done when", and the most kept of what an agent reports.
const WHEN_CHARS: usize = 300;
const RESULT_CHARS: usize = 2000;

/// How long an ask may take to choose before the to-do says it didn't finish
/// (a restart in between leaves nothing to say so).
const CHOOSING_MINUTES: i64 = 15;
/// How long a finished run's file check may still be on its way.
const CHECKING_MINUTES: i64 = 10;
/// How long a finished to-do waits for the node that closes it before it
/// comes back to the owner (that node may be asleep).
const CLOSING_MINUTES: i64 = 60;
/// The most open handed-over to-dos looked at.
const OPEN_MOST: usize = 5000;
/// How far back a finished to-do, or agents' talk nobody settled, is listed.
const LOOK_BACK_DAYS: i64 = 7;

/// Every hand-over's brief ends with this, whatever runs the agent.
pub(super) const FINISH: &str =
    "When you have finished, begin your final answer with DONE or NOT DONE, \
                      then say what you did or what is still missing.";

/// A hand-over as the owner (or, `via`, a program speaking for them) asks it.
#[derive(Debug, Default, Clone)]
pub struct Give<'a> {
    /// `ask`, an agent's id, or a name only one agent has.
    pub to: &'a str,
    pub request: &'a str,
    /// What "done" means, or (`decides: file`) the file it must leave.
    pub when: &'a str,
    /// `agent` (or empty), `me` or `file`.
    pub decides: &'a str,
    /// Handed over by a program through MCP, not in Hearthloom.
    pub via: Option<&'a str>,
    pub note: GiveNote<'a>,
}

/// A task's own words, for one given without any said: its line, or all its
/// row says where that is more than its line and its note.
pub fn own_words(state: &AppState, task_id: &str) -> Result<String> {
    let task = state
        .store
        .task(task_id)?
        .ok_or_else(|| anyhow!("no such task"))?;
    let now = state.store.task_text(&state.home, &task)?;
    Ok(match now.rest {
        Some(_) => task.description,
        None => now.line,
    })
}

/// Why the owner can't give this agent work now. "Ask may use" is not asked:
/// the owner named the agent, as with a standing order.
pub(super) fn cannot_take(state: &AppState, agent: &AgentRow) -> Option<String> {
    if state.store.agent_stopped(&agent.id) {
        return Some("Stopped. Start it again on the Agents page.".into());
    }
    if !agent.enabled {
        return Some("Switched off on the Agents page.".into());
    }
    None
}

pub(super) fn minutes_since(at: Option<&str>) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(at?).ok()?;
    Some(chrono::Utc::now().signed_duration_since(at).num_minutes())
}

fn clip(text: &str, most: usize) -> String {
    text.trim().chars().take(most).collect()
}

/// What a run that ended well comes to: a word the Desk shows, or — on whose
/// word — that the to-do is done (`said` | `checked` | `you`). A run that said
/// neither DONE nor NOT DONE closes nothing by itself: the owner looks.
fn outcome(state: &AppState, kept: &Value, job: &AgentTaskRow) -> Result<Outcome> {
    let said = hearthloom_core::store::says_done(job.result.as_deref());
    if said == Some(false) {
        return Ok(Outcome::Stands("not_done"));
    }
    let checks = state.store.task_checks(&job.id)?;
    let by_owner = checks.checks.iter().enumerate().any(|(i, c)| {
        matches!(c, Check::Owner { .. }) && !checks.results.iter().any(|r| r.index == i)
    });
    let decides = kept["done"]["decides"].as_str().unwrap_or("agent");
    Ok(match checks.verdict() {
        Some("passed") if decides == "me" => Outcome::Done("you"),
        Some("passed") => Outcome::Done("checked"),
        Some("failed") if decides == "me" => Outcome::Stands("not_yet"),
        Some("waiting") if by_owner => Outcome::Stands("check"),
        Some("waiting")
            if minutes_since(Some(&job.updated_at)).is_some_and(|m| m < CHECKING_MINUTES) =>
        {
            Outcome::Stands("done")
        }
        Some(_) => Outcome::Stands("unproven"),
        None if decides == "agent" && said == Some(true) => Outcome::Done("said"),
        None => Outcome::Stands("check"),
    })
}

enum Outcome {
    Stands(&'static str),
    Done(&'static str),
}

/// Where a handed-over to-do that isn't finished stands: one word the Desk
/// shows, whose turn it is, and the agent it is with.
pub(super) fn standing(
    state: &AppState,
    kept: &Value,
    agents: &[(AgentRow, String)],
) -> Result<Value> {
    let mut out = json!({
        "to": kept["to"], "at": kept["at"], "ask_id": kept["ask_id"], "job": kept["job"],
        "done": kept["done"], "agent": null, "agent_id": null, "note": null,
    });
    let name = |id: Option<&str>| {
        id.and_then(|id| agents.iter().find(|(a, _)| a.id == id))
            .map(|(a, _)| a.name.clone())
    };
    let open = !state.store.vault_status().0;
    let said = kept["state"].as_str().unwrap_or("choosing");
    let word: &str = if kept["closed"].is_object() {
        out["agent"] = kept["closed"]["by"].clone();
        "reopened"
    } else if said == "taken_back" {
        said
    } else if kept["pull"] == json!(true) {
        out["agent_id"] = kept["to"].clone();
        out["agent"] = json!(name(kept["to"].as_str()));
        out["pull"] = json!(true);
        if open {
            out["note"] = kept["result"].clone();
        }
        said
    } else if let Some(id) = kept["job"].as_str() {
        match state.store.agent_task(id)? {
            None => "given", // its row hasn't reached this node yet
            Some(job) => {
                out["agent"] = json!(name(job.agent_id.as_deref()));
                out["agent_id"] = json!(job.agent_id);
                if open {
                    out["note"] = json!(job
                        .result
                        .as_deref()
                        .or(job.error.as_deref())
                        .map(|r| clip(r, WHEN_CHARS)));
                }
                match job.status.as_str() {
                    _ if job.agent_id.is_none() => "no_agent",
                    "proposed" | "queued" | "running"
                        if state
                            .store
                            .task_approvals(&job.id)?
                            .iter()
                            .any(|a| a["status"] == "pending") =>
                    {
                        "needs_you"
                    }
                    "proposed" | "queued" => "queued",
                    "running" => "running",
                    "refused" => "refused",
                    "cancelled" => "cancelled",
                    "done" => match outcome(state, kept, &job)? {
                        Outcome::Stands(word) => word,
                        Outcome::Done(_)
                            if minutes_since(Some(&job.updated_at))
                                .is_some_and(|m| m > CLOSING_MINUTES) =>
                        {
                            "check"
                        }
                        Outcome::Done(_) => "done",
                    },
                    _ => "failed",
                }
            }
        }
    } else if said == "choosing"
        && minutes_since(kept["at"].as_str()).is_none_or(|m| m > CHOOSING_MINUTES)
    {
        "failed"
    } else {
        said
    };
    out["state"] = json!(word);
    out["side"] = json!(if with_agent(word) { "agent" } else { "me" });
    Ok(out)
}

/// Is it with someone else for now?
fn with_agent(word: &str) -> bool {
    under_way(word) || matches!(word, "waiting" | "picked_up" | "done")
}

/// Is it being worked on by an agent Hearthloom runs (so it can't be given
/// again)? What waits on a connected app can: it may never look.
fn under_way(word: &str) -> bool {
    matches!(
        word,
        "choosing" | "given" | "needs_you" | "queued" | "running"
    )
}

/// WHAT THE DESK'S LIST NEEDS (`GET /v1/tasks/handoffs`): who a to-do can go
/// to and the owner's last choice; where each open handed-over to-do stands
/// (`tasks`; one without a row there is simply the owner's); the work asked
/// of agents that isn't a to-do — through Ask, or a schedule, one row each
/// (`other`); what agents are settling with each other (`own`) and the tasks
/// they made (`own_tasks`, own_tasks.rs, with what became of those that
/// ended); and what agents finished lately (`finished`), which the owner can
/// reopen. An
/// agent's role, and any agent's words, show only with the vault open.
pub fn view(state: &AppState) -> Result<Value> {
    let agents = super::all_agents(state);
    let open = !state.store.vault_status().0;
    let listed: Vec<Value> = agents
        .iter()
        .map(|(a, node)| {
            let role = open
                .then(|| state.store.agent_charter(&a.id).ok())
                .flatten()
                .map(|c| c.role)
                .filter(|r| !r.trim().is_empty());
            json!({"id": a.id, "name": a.name, "node": node, "role": role,
                   "pull": super::is_connected_app(a), "cannot": cannot_take(state, a)})
        })
        .collect();
    let ask_cannot = if state.llm.is_none() {
        Some(super::ask_elsewhere(state).0)
    } else if !agents
        .iter()
        .any(|(a, _)| super::ask_may_not_use(state, a).is_none())
    {
        Some("None of your agents lets Ask use it. Change that on an agent's page.".to_string())
    } else {
        None
    };
    // the open ones and the finished ones are read apart, so a long history
    // never pushes out one an agent still has
    let mut kept = state.store.task_handoffs(true, true, OPEN_MOST)?;
    kept.extend(state.store.task_handoffs(true, false, 300)?);
    // the last thing the owner (not a program) chose
    let last = kept
        .iter()
        .filter(|k| k.handoff["via"].is_null())
        .max_by(|a, b| a.handoff["at"].as_str().cmp(&b.handoff["at"].as_str()))
        .map(|k| k.handoff["to"].clone());
    let mut threads = threads(state, open)?;
    let made = super::own_tasks::view(state, &mut threads)?;
    let mut tasks = serde_json::Map::new();
    let mut jobs = HashSet::new();
    let mut finished = Vec::new();
    for k in &kept {
        if k.status == "done" {
            let closed = &k.handoff["closed"];
            if closed.is_object()
                && minutes_since(closed["at"].as_str())
                    .is_some_and(|m| m <= LOOK_BACK_DAYS * 24 * 60)
            {
                finished.push(json!({
                    "id": k.id, "description": k.description, "agent": closed["by"],
                    "agent_id": closed["agent_id"], "how": closed["how"], "at": closed["at"],
                    "job": k.handoff["job"],
                    // a connected app has no run to open: what it said is here
                    "result": open.then(|| k.handoff["result"].clone()),
                }));
            }
            continue;
        }
        let mut stands = standing(state, &k.handoff, &agents)?;
        if let Some(job) = k.handoff["job"].as_str() {
            jobs.insert(job.to_string());
            stands["steps"] = json!(threads.remove(job).unwrap_or_default());
        }
        tasks.insert(k.id.clone(), stands);
    }
    finished.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    finished.truncate(20);
    let mut other = Vec::new();
    for job in state.store.agent_tasks(200, open)? {
        if jobs.contains(&job.id)
            || made.jobs.contains(&job.id)
            || job.agent_id.is_none()
            || !matches!(job.status.as_str(), "proposed" | "queued" | "running")
        {
            continue;
        }
        let mut row = standing(state, &json!({"job": job.id}), &agents)?;
        let order = job
            .order_id
            .as_deref()
            .and_then(|id| state.store.order(id).ok().flatten());
        row["id"] = json!(job.id);
        row["from"] = json!(if job.order_id.is_some() {
            "schedule"
        } else if job.ask_id.is_some() {
            "ask"
        } else {
            "agents"
        });
        row["what"] = json!(order.map_or_else(|| clip(&job.request, 160), |o| o.name));
        row["steps"] = json!(threads.remove(&job.id).unwrap_or_default());
        other.push(row);
    }
    let mut own: Vec<Value> = threads.into_values().flatten().collect();
    own.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    Ok(json!({
        "agents": listed, "ask": {"cannot": ask_cannot}, "last": last,
        "tasks": tasks, "other": other, "own": own, "finished": finished,
        "own_tasks": made.tasks, "own_finished": made.finished, "own_ended": made.ended,
    }))
}

/// What agents are saying to each other and haven't settled, by the run that
/// started each thread ("" when none did): so talk about a to-do shows inside
/// it, never as a row of its own.
fn threads(state: &AppState, open: bool) -> Result<HashMap<String, Vec<Value>>> {
    let since = LOOK_BACK_DAYS * 24 * 60;
    let mut seen: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for m in state.store.messages_window(None, false, 300, 0)? {
        seen.entry(m.thread.clone()).or_default().push(m); // newest first
    }
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (thread, messages) in seen {
        let between_agents = messages
            .iter()
            .all(|m| m.sender.starts_with("agent:") && m.recipient.starts_with("ag_"));
        let sent: Vec<_> = messages.iter().filter(|m| m.status == "sent").collect();
        let (Some(latest), Some(first)) = (sent.first(), sent.last()) else {
            continue;
        };
        if !between_agents
            || sent.iter().any(|m| m.settles)
            || minutes_since(Some(&latest.sent_at)).is_none_or(|m| m > since)
        {
            continue;
        }
        out.entry(first.task_id.clone().unwrap_or_default())
            .or_default()
            .push(json!({
                "thread": thread, "between": [first.sender_name, first.recipient_name],
                "messages": sent.len(), "at": latest.sent_at,
                "about": open.then(|| clip(&hearthloom_core::one_line(&first.body), 160)),
            }));
    }
    Ok(out)
}

/// The words to hand over, checked by themselves, and how it will be known
/// that it is done.
fn words_checked(give: &Give) -> Result<Vec<Check>> {
    if give.request.trim().is_empty() {
        bail!("say what the agent should do");
    }
    if give.request.trim().chars().count() > REQUEST_CHARS {
        bail!("that's too long to hand over: keep it under {REQUEST_CHARS} characters");
    }
    let when = give.when.trim();
    if when.chars().count() > WHEN_CHARS {
        bail!("keep \"done when\" under {WHEN_CHARS} characters");
    }
    Ok(match give.decides {
        "" | "agent" => vec![],
        "me" if when.is_empty() => vec![Check::Owner {
            question: "Is this done the way you wanted?".into(),
        }],
        "me" => vec![Check::Owner {
            question: when.into(),
        }],
        "file" if when.is_empty() => bail!("name the file the agent must leave"),
        "file" => vec![Check::parse(&format!("file {when}"))?],
        other => bail!("who decides it's done is agent, me or file (not {other:?})"),
    })
}

/// The to-do and the words to hand over, checked: it is open, and not already
/// with an agent.
fn ready(state: &AppState, task_id: &str, give: &Give) -> Result<(TaskRow, Vec<Check>)> {
    let checks = words_checked(give)?;
    let task = state
        .store
        .task(task_id)?
        .ok_or_else(|| anyhow!("no such task"))?;
    if !matches!(task.status.as_str(), "open" | "backlog") {
        bail!("only an open task can be given to an agent");
    }
    if let Some(kept) = state.store.task_handoff(task_id)? {
        let now = standing(state, &kept, &super::all_agents(state))?;
        if under_way(now["state"].as_str().unwrap_or("")) {
            bail!(
                "this task is already with {}",
                now["agent"].as_str().unwrap_or("Ask")
            );
        }
    }
    Ok((task, checks))
}

/// What the agent is told: the owner's words, the task's note, what done
/// means, and how to say it is done.
fn told(words: &str, note: Option<&GivenNote>, when: &str, decides: &str) -> String {
    let when = when.trim();
    let done = match decides {
        _ if when.is_empty() => String::new(),
        "file" => format!("\n\nLeave the result in this file: {when}"),
        _ => format!("\n\nDone when: {when}"),
    };
    match note {
        None => format!("{}{done}\n\n{FINISH}", words.trim()),
        Some(note) => format!(
            "{}\n\n{}{}\n\n{FINISH}",
            given_note::beside(words.trim()),
            note.fenced(),
            given_note::beside(&done)
        ),
    }
}

/// Say on a hand-over's answer whether the task's note went along, and why it
/// didn't.
fn say_of_the_note(answer: &mut Value, went: bool, left: Option<&str>) {
    answer["note_sent"] = json!(went);
    if let Some(why) = left {
        answer["note_left"] = json!(why);
    }
}

/// What the row keeps of a hand-over from the start, the runs it was given for
/// before with it (core agent_log.rs `TODO_RUNS`).
fn begun(state: &AppState, to: &str, task: &TaskRow, give: &Give) -> Result<Value> {
    // a form or a workout is the owner's to fill in, so theirs to close
    let decides = match give.decides {
        "file" => "file",
        "me" => "me",
        _ if matches!(task.kind.as_str(), "form" | "workout") => "me",
        _ => "agent",
    };
    Ok(json!({
        "to": to, "turn": uuid::Uuid::new_v4().simple().to_string(), "at": now_utc(), "node": super::node_id(state), "via": give.via,
        "words": give.request.trim(),
        "done": {"decides": decides, "when": give.when.trim()},
        "earlier": state.store.runs_of_todo(&task.id)?,
    }))
}

const OWNER: &str = "human:dashboard";

/// `by`: whose doing this change is, in the record of changes.
fn keep(state: &AppState, by: &str, task_id: &str, handoff: &Value) -> Result<()> {
    state
        .store
        .set_task_handoff(&Actor::new(by), task_id, handoff)?;
    crate::bus::touch(state, "operational.changed");
    Ok(())
}

/// The agent a task of this life area is given to, if it can take it now.
fn taker(state: &AppState, give: &Give, area: &str) -> Result<AgentRow> {
    let agent = super::supervision::find(state, give.to)
        .map_err(|_| anyhow!("no one agent is called {:?}", give.to.trim()))?;
    if let Some(why) = cannot_take(state, &agent) {
        bail!("{}: {why}", agent.name);
    }
    if super::is_connected_app(&agent) {
        if give.via.is_some() {
            bail!("only you can give work to a connected app, on the Desk");
        }
        if area == "private" {
            bail!("this task is in your vault, which no connected app sees");
        }
        if give.decides == "file" {
            bail!("Hearthloom can't see the files {} works with", agent.name);
        }
    }
    Ok(agent)
}

/// EVERYTHING `give` AND `ask_begins` REFUSE, asked of a task that isn't made
/// yet and the note it will have, so that a refusal changes nothing
/// (suggested.rs).
pub(super) fn check(state: &AppState, give: &Give, area: &str, note: Option<&str>) -> Result<()> {
    words_checked(give)?;
    let to_ask = give.to.trim() == ASK;
    if to_ask {
        ask_can(state)?;
    } else {
        taker(state, give, area)?;
    }
    // one in the vault stays there
    let Some(note) = note.filter(|_| area != "private") else {
        return Ok(());
    };
    let note = GivenNote::not_made(note);
    given_note::fits(&if to_ask {
        given_note::with_note(&question(give), &note)
    } else {
        told(give.request, Some(&note), give.when, give.decides)
    })
}

/// Give it to the agent the owner chose. Claimed as `read`: a harness that
/// shows Hearthloom each action has every further one judged as it comes, and
/// for the others `dispatch_classes` judges the send on everything they can
/// do. A connected app is only told when it looks.
pub fn give(state: &AppState, task_id: &str, give: &Give) -> Result<Value> {
    let (todo, checks) = ready(state, task_id, give)?;
    let agent = taker(state, give, &todo.scope)?;
    let mut kept = begun(state, &agent.id, &todo, give)?;
    let words = give.request.trim();
    let Going { note, left } = given_note::going(state, &todo, give.note, Some(&agent), |note| {
        told(words, Some(note), give.when, give.decides)
    })?;
    if super::is_connected_app(&agent) {
        kept["pull"] = json!(true);
        kept["state"] = json!("waiting");
        // which one and no more: the app is shown its words as it asks
        if let Some(note) = &note {
            kept["note"] = json!({"id": note.id, "version": note.version});
        }
        keep(state, OWNER, task_id, &kept)?;
        let mut answer = json!({"waiting": true});
        say_of_the_note(&mut answer, note.is_some(), left.as_deref());
        return Ok(answer);
    }
    let private = todo.scope == "private";
    let unread = note.as_ref().and_then(GivenNote::unread);
    let through = give
        .via
        .map(|by| format!("handed over through MCP by {by}, not by you in Hearthloom"));
    let tainted = match (through, unread) {
        (Some(through), Some(unread)) => Some(format!("{through}; {unread}")),
        (through, unread) => through.or(unread.map(String::from)),
    };
    let taint_labels: Vec<ContentLabel> = note
        .iter()
        .filter(|_| unread.is_some())
        .map(GivenNote::as_read)
        .collect();
    let mut labels = vec![ContentLabel::owner_words(words)];
    labels.extend(note.as_ref().map(GivenNote::label));
    let actor = Actor::new(OWNER);
    let job = state.store.create_agent_task_labelled(
        &actor,
        None,
        Some(&agent.id),
        words,
        &told(words, note.as_ref(), give.when, give.decides),
        &["read".into()],
        tainted.as_deref(),
        private,
        &taint_labels,
        None,
        &labels,
    )?;
    if !checks.is_empty() {
        state
            .store
            .set_task_checks(&actor, &job.id, None, &checks)?;
    }
    kept["job"] = json!(job.id);
    let by = if give.via.is_some() {
        "agent:mcp"
    } else {
        OWNER
    };
    keep(state, by, task_id, &kept)?;
    // nobody saw a program's words, or a note somebody else wrote: they wait
    // for the owner's OK even where the taint rule is off and the agent may do
    // anything
    let mut card = super::hand_over_held(
        state,
        &actor,
        &agent,
        &job,
        private,
        give.via
            .map(|_| "a program handed this over, so it waits for your OK")
            .or(unread),
    )?;
    say_of_the_note(&mut card, note.is_some(), left.as_deref());
    super::kick();
    crate::bus::touch(state, "operational.changed");
    Ok(card)
}

/// What Ask is asked when it is to choose the agent. `question` starts with
/// the owner's words, since an agent may be told it as is, and holds none of
/// the task's note, since it is kept and shown as the owner's: `note` goes
/// beside it. `ask_ended` must name this hand-over's `turn`.
pub struct Choosing {
    pub question: String,
    pub turn: String,
    pub note: Option<GivenNote>,
    pub answer: Value,
}

/// Can Ask choose an agent now?
fn ask_can(state: &AppState) -> Result<()> {
    if let Some(why) = view(state)?["ask"]["cannot"].as_str() {
        bail!("{why}");
    }
    Ok(())
}

/// Ask is to choose: the to-do says so, and what to ask comes back.
pub fn ask_begins(state: &AppState, task_id: &str, give: &Give) -> Result<Choosing> {
    ask_can(state)?;
    choosing(state, task_id, give)
}

/// What Ask is asked, without the note.
fn question(give: &Give) -> String {
    format!(
        "{}\n\n(This is a task from my Desk. Hand it to whichever of my agents fits it best, \
         and pass on how it should say it has finished.)",
        told(give.request, None, give.when, give.decides)
    )
}

pub(super) fn choosing(state: &AppState, task_id: &str, give: &Give) -> Result<Choosing> {
    let (todo, _) = ready(state, task_id, give)?;
    let question = question(give);
    let Going { note, left } = given_note::going(state, &todo, give.note, None, |note| {
        given_note::with_note(&question, note)
    })?;
    let mut kept = begun(state, ASK, &todo, give)?;
    kept["state"] = json!("choosing");
    keep(state, OWNER, task_id, &kept)?;
    let mut answer = json!({"choosing": true});
    say_of_the_note(&mut answer, note.is_some(), left.as_deref());
    Ok(Choosing {
        question,
        turn: kept["turn"].as_str().unwrap_or("").to_string(),
        note,
        answer,
    })
}

/// What the ask came to: a hand-off (its agent task, which gets the to-do's
/// check), an answer or question instead, or a failure. It only counts for the
/// hand-over it was asked for (`turn`): if the owner took the to-do back, gave
/// it to someone else or finished it meanwhile, what Ask started is stopped
/// and the to-do is left as it is.
pub fn ask_ended(
    state: &AppState,
    task_id: &str,
    turn: &str,
    ask_id: Option<&str>,
    job: Option<&str>,
    ok: bool,
) {
    let recorded = (|| -> Result<()> {
        let mut kept = state.store.task_handoff(task_id)?.unwrap_or_default();
        let open = state
            .store
            .task(task_id)?
            .is_some_and(|t| matches!(t.status.as_str(), "open" | "backlog"));
        if !open || kept["turn"] != json!(turn) || kept["state"] != "choosing" {
            if let Some(job) = job {
                super::cancel(state, job, OWNER)?;
            }
            return Ok(());
        }
        kept["ask_id"] = json!(ask_id);
        kept["job"] = json!(job);
        kept["state"] = json!(if !ok {
            "failed"
        } else if job.is_some() {
            "given"
        } else {
            "answered"
        });
        if let Some(job) = job {
            let when = kept["done"]["when"].as_str().unwrap_or("");
            let check = match kept["done"]["decides"].as_str() {
                Some("file") => Check::parse(&format!("file {when}")).ok(),
                Some("me") => Some(Check::Owner {
                    question: if when.is_empty() {
                        "Is this done the way you wanted?".into()
                    } else {
                        when.into()
                    },
                }),
                _ => None,
            };
            if let Some(check) = check {
                // a task that came with checks of its own keeps those
                let _ = state
                    .store
                    .set_task_checks(&Actor::new(OWNER), job, None, &[check]);
            }
        }
        keep(state, "system:handoff", task_id, &kept)
    })();
    if let Err(err) = recorded {
        tracing::warn!("a to-do's hand-over by Ask wasn't recorded: {err:#}");
    }
}

/// The owner takes it back: a run that hasn't ended is stopped, and the to-do
/// is the owner's again.
pub fn take_back(state: &AppState, task_id: &str) -> Result<()> {
    let mut kept = state
        .store
        .task_handoff(task_id)?
        .ok_or_else(|| anyhow!("this task isn't with an agent"))?;
    let now = standing(state, &kept, &super::all_agents(state))?;
    if now["side"] != "agent" {
        bail!("this task isn't with an agent");
    }
    if under_way(now["state"].as_str().unwrap_or("")) {
        if let Some(job) = kept["job"].as_str() {
            super::cancel(state, job, OWNER)?;
        }
    }
    kept["earlier"] = json!(state.store.runs_of_todo(task_id)?);
    kept["job"] = Value::Null;
    kept["pull"] = json!(false);
    kept["state"] = json!("taken_back");
    keep(state, OWNER, task_id, &kept)
}

/// CLOSE WHAT AGENTS FINISHED (the runner's tick, and the moment an owner's
/// answer lands): each to-do handed over on this node whose run ended and
/// whose "done" is met. Returns how many.
pub fn settle(state: &AppState) -> usize {
    let me = super::node_id(state);
    let mut closed = 0;
    for todo in state
        .store
        .task_handoffs(false, true, OPEN_MOST)
        .unwrap_or_default()
    {
        let kept = &todo.handoff;
        if kept["node"] != json!(me) || kept["closed"].is_object() {
            continue;
        }
        let Some(job) = kept["job"]
            .as_str()
            .and_then(|id| state.store.agent_task(id).ok().flatten())
            .filter(|j| j.status == "done")
        else {
            continue;
        };
        let Ok(Outcome::Done(how)) = outcome(state, kept, &job) else {
            continue;
        };
        let name = super::all_agents(state)
            .into_iter()
            .find(|(a, _)| Some(&a.id) == job.agent_id.as_ref())
            .map_or_else(|| "an agent".to_string(), |(a, _)| a.name);
        match close(state, &todo, how, &name, job.agent_id.as_deref()) {
            Ok(()) => closed += 1,
            Err(err) => tracing::warn!("a to-do an agent finished wasn't closed: {err:#}"),
        }
    }
    closed
}

fn close(
    state: &AppState,
    todo: &HandedOver,
    how: &str,
    name: &str,
    agent_id: Option<&str>,
) -> Result<()> {
    let line = match how {
        "checked" => format!("{name} (the file it had to leave is there)"),
        "you" => format!("{name} (confirmed by the owner)"),
        _ => format!("{name} (its own word; not checked)"),
    };
    state.store.complete_task_by(
        &Actor::new("system:handoff"),
        &state.home,
        &todo.id,
        None,
        Some(DoneBy {
            line,
            owner_confirmed: how == "you",
        }),
    )?;
    let mut kept = todo.handoff.clone();
    kept["closed"] = json!({"at": now_utc(), "how": how, "by": name, "agent_id": agent_id});
    keep(state, "system:handoff", &todo.id, &kept)
}

/// The owner ticked a to-do off: an agent still at it is stopped, and a
/// question waiting about a run that ended is answered with it. (Reopening it
/// lets go of the hand-over: core `uncomplete_task`.)
pub fn ticked(state: &AppState, task_id: &str) {
    let Some(job) = state
        .store
        .task_handoff(task_id)
        .ok()
        .flatten()
        .and_then(|k| k["job"].as_str().map(String::from))
    else {
        return;
    };
    if state.store.agent_task(&job).is_ok_and(|j| {
        j.is_some_and(|j| matches!(j.status.as_str(), "proposed" | "queued" | "running"))
    }) {
        if let Err(err) = super::cancel(state, &job, OWNER) {
            tracing::warn!("the agent on a to-do the owner ticked off wasn't stopped: {err:#}");
        }
        return;
    }
    let Ok(held) = state.store.task_checks(&job) else {
        return;
    };
    for (i, check) in held.checks.iter().enumerate() {
        if matches!(check, Check::Owner { .. }) && !held.results.iter().any(|r| r.index == i) {
            let _ = super::checks::answer(
                state,
                &Actor::new(OWNER),
                &job,
                i,
                true,
                "you ticked it off",
            );
        }
    }
}

/* ————— an agent's side (the MCP `tasks` tool, mcp_tasks.rs) ————— */

/// What the owner gave this agent and it hasn't finished — never what is in
/// the vault, nor anything of the to-do but the words handed over and, for a
/// connected app, the note given with them (`details`), read now
/// (`given_note::for_app`): one it may no longer have is `details_gone`.
pub fn given_to(state: &AppState, agent_id: &str) -> Result<Vec<Value>> {
    let agents = super::all_agents(state);
    let mut out = Vec::new();
    for todo in state.store.task_handoffs(false, true, OPEN_MOST)? {
        if todo.scope == "private" {
            continue;
        }
        let now = standing(state, &todo.handoff, &agents)?;
        if now["agent_id"] != json!(agent_id) || now["side"] != "agent" {
            continue;
        }
        let done = &todo.handoff["done"];
        let mut row = json!({
            "id": todo.id, "state": now["state"], "given_at": todo.handoff["at"],
            "what": todo.handoff["words"],
            "done_when": done["when"].as_str().filter(|w| !w.is_empty()),
            "who_decides_done": match done["decides"].as_str() {
                Some("me") => "the owner",
                Some("file") => "Hearthloom, by looking for the file",
                _ => "you",
            },
        });
        if todo.handoff["note"].is_object() {
            match given_note::for_app(state, &todo.id, &todo.handoff["note"]) {
                Some((text, writer)) => {
                    row["details"] = json!(text);
                    row["details_by"] = json!(writer);
                }
                None => row["details_gone"] = json!("ask the owner to give it again"),
            }
        }
        out.push(row);
    }
    Ok(out)
}

/// A connected app says how a to-do it was given stands: `start`, `done` or
/// `not_done`, with what it did or what is missing.
pub fn report(
    state: &AppState,
    agent: &AgentRow,
    id: &str,
    mode: &str,
    result: &str,
) -> Result<Value> {
    let todo = state
        .store
        .task_handoffs(false, true, OPEN_MOST)?
        .into_iter()
        .find(|t| t.id == id && t.scope != "private")
        .filter(|t| {
            given_to(state, &agent.id).is_ok_and(|mine| mine.iter().any(|m| m["id"] == json!(t.id)))
        })
        .ok_or_else(|| anyhow!("no open task {id} is yours (list shows what you were given)"))?;
    let mut kept = todo.handoff.clone();
    if kept["pull"] != json!(true) {
        bail!("Hearthloom runs this one: it is finished when your run ends. {FINISH}");
    }
    let by = format!("agent:{}", agent.id);
    let result = clip(result, RESULT_CHARS);
    if mode == "start" {
        kept["state"] = json!("picked_up");
        keep(state, &by, id, &kept)?;
        super::agent_log::app_reported(state, agent, &todo, "started", "")?;
        return Ok(json!({"id": id, "state": "picked_up"}));
    }
    if result.is_empty() {
        bail!("say in `result` what you did, or what is missing");
    }
    kept["result"] = json!(result);
    let owner_decides = kept["done"]["decides"] == "me";
    let (word, title) = match mode {
        "done" if owner_decides => ("check", format!("Check {}'s work", agent.name)),
        "done" => ("done", format!("{} finished a task", agent.name)),
        _ => ("not_done", format!("{} couldn't finish a task", agent.name)),
    };
    kept["state"] = json!(word);
    keep(state, &by, id, &kept)?;
    let moment = if word == "not_done" {
        "didnt_finish"
    } else {
        "finished"
    };
    super::agent_log::app_reported(state, agent, &todo, moment, &result)?;
    if word == "done" {
        let todo = HandedOver {
            handoff: kept,
            ..todo.clone()
        };
        close(state, &todo, "said", &agent.name, Some(&agent.id))?;
    }
    let _ = state.store.notify(
        &Actor::new("system:handoff"),
        "system:handoff",
        "info",
        &title,
        &clip(&todo.description, 160),
        Some(("#/desk", Some("see it"))),
        Some(&format!("handoff:{id}:{word}:{}", now_utc())),
    );
    crate::bus::touch(state, "notification.created");
    Ok(json!({"id": id, "state": word, "note": match word {
        "done" => "closed on the owner's Desk, on your word",
        "check" => "the owner will check it and close it",
        _ => "back with the owner",
    }}))
}
