//! AN AGENT'S TASKS as its page reads them (`GET /v1/agents/tasks`), and what
//! one task's card says beside its rows (`task_card`): what was asked and by
//! whom, how it stands in a sentence (`jobs.rs`), how it ended, its report,
//! its cost.
//!
//! Which tasks there are, in what order and how many is core
//! `store/agent_work.rs`, the vault's left out there. WHAT A RUN SAID is shown
//! with the vault shut only if its report may be read now: `closed`, for the
//! list and the card alike.

use std::collections::HashMap;

use anyhow::Result;
use hearthloom_core::store::{
    ended_words, report_body, task_line, AgentRow, AgentTaskRow, RunEnd, RunTodo, WorkMark,
    WorkState, PRESET_PROCEDURE,
};
use hearthloom_core::{one_line, unseen};
use serde_json::{json, Value};

use super::jobs::{agents_by_id, Job};
use super::orders::Hosts;
use crate::AppState;

/// How much of what a run said a row shows.
const EXCERPT_CHARS: usize = 300;

type Agents = HashMap<String, (AgentRow, String)>;

/// Is what each of these runs said closed to this viewer now? Never with the
/// vault open; with it shut, unless the run's report may be read (core
/// `agent_runs_standing`, the rule of what agents tell the owner).
fn closed(state: &AppState, tasks: &[AgentTaskRow]) -> Result<Vec<bool>> {
    if !state.store.vault_status().0 {
        return Ok(vec![false; tasks.len()]);
    }
    let standing = state.store.agent_runs_standing(tasks)?;
    Ok(tasks
        .iter()
        .zip(standing)
        .map(|(task, stands)| {
            let said = match task.status.as_str() {
                // why it waits is Hearthloom's word
                "proposed" | "queued" | "running" => task.result.as_deref(),
                _ => ended_words(task),
            };
            said.is_some_and(|s| !s.trim().is_empty()) && !stands.owner
        })
        .collect())
}

/// The beginning of a text, cut at a word; its line breaks stay.
fn beginning(text: &str, most: usize) -> String {
    let text = text.trim();
    let Some((end, _)) = text.char_indices().nth(most) else {
        return text.to_string();
    };
    let kept = &text[..end];
    let kept = match kept.rfind(char::is_whitespace) {
        // one long word is cut where it has to be
        Some(at) if at > end / 2 && !text[end..].starts_with(char::is_whitespace) => &kept[..at],
        _ => kept,
    };
    format!("{}…", kept.trim_end())
}

/// What a run that ended said, as a row shows it; nothing when the sentence
/// on how it stands has said it already.
fn excerpt(task: &AgentTaskRow, says: &str) -> Option<String> {
    let text = beginning(report_body(ended_words(task)?), EXCERPT_CHARS);
    let shown = unseen::reveal(&text).into_owned();
    let told = task.status != "done"
        && says
            .to_lowercase()
            .contains(&one_line(&shown).trim_end_matches('.').to_lowercase());
    (!shown.is_empty() && !told).then_some(shown)
}

/// What was asked, in a line.
pub(super) fn asked_line(words: &str) -> String {
    unseen::reveal(&one_line(&task_line(words))).into_owned()
}

fn agent_json(agents: &Agents, id: Option<&str>) -> Value {
    let name = match id {
        Some(id) => agents
            .get(id)
            .map_or("An agent you removed", |(a, _)| a.name.as_str()),
        None => "No agent yet",
    };
    json!({"id": id, "name": unseen::reveal(&one_line(name))})
}

/// Who asked for it.
fn from(state: &AppState, task: &AgentTaskRow, todo: Option<&RunTodo>, agents: &Agents) -> Value {
    let (kind, name) = if let Some(order) = &task.order_id {
        let order = state.store.order(order).ok().flatten();
        let name = order.map_or("A schedule you deleted".into(), |o| one_line(&o.name));
        ("schedule", Some(name))
    } else if let Some(by) = super::own_tasks::asked_by(task) {
        let maker = agents.get(by).map(|(a, _)| a);
        let app = maker.is_some_and(super::is_connected_app);
        let name = maker.map_or("An agent you removed".into(), |a| one_line(&a.name));
        (if app { "app" } else { "agent" }, Some(name))
    } else if task.ask_id.is_some() {
        ("ask", None)
    } else if todo.is_some_and(|t| t.by_program) {
        ("app", Some("A program".into()))
    } else {
        ("you", None)
    };
    json!({
        "kind": kind,
        "name": name.map(|n| unseen::reveal(&n).into_owned()),
        "todo": todo.map(|t| &t.id),
    })
}

/// Where it stands, in the words of the design: working, waiting, or how it
/// ended.
fn state_word(job: &Job) -> &'static str {
    match job.end() {
        Some(RunEnd::Finished) => "finished",
        Some(RunEnd::Unfinished) => "unfinished",
        Some(RunEnd::Stopped) => "stopped",
        Some(RunEnd::Declined) => "declined",
        None if job.going() => "working",
        None => "waiting",
    }
}

/// How long it took, or has taken until now; its waits for an OK are in it.
fn seconds(job: &Job) -> Option<i64> {
    let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).ok();
    let started = at(job.started.as_deref()?)?;
    let end = match (&job.finished, job.task.status.as_str()) {
        (Some(end), _) => at(end)?.to_utc(),
        (None, "running") => chrono::Utc::now(),
        _ => return None,
    };
    Some((end - started.to_utc()).num_seconds().max(0))
}

/// One look at some tasks: what their rows are made from.
struct Look<'a> {
    state: &'a AppState,
    hosts: Hosts,
    agents: Agents,
    todos: HashMap<String, RunTodo>,
    /// The viewer's vault is open.
    open: bool,
}

impl<'a> Look<'a> {
    fn new<'t>(state: &'a AppState, of: impl Iterator<Item = &'t AgentTaskRow>) -> Result<Self> {
        let open = !state.store.vault_status().0;
        let ids: Vec<&str> = of.map(|t| t.id.as_str()).collect();
        let mut todos = state.store.agent_run_todos(&ids)?;
        todos.retain(|_, t| open || !t.private);
        Ok(Look {
            state,
            hosts: Hosts::default(),
            agents: agents_by_id(state),
            todos,
            open,
        })
    }

    fn job(&self, task: AgentTaskRow) -> Result<Job> {
        Job::of(self.state, &self.hosts, &self.agents, task)
    }

    fn rows(&self, tasks: Vec<AgentTaskRow>) -> Result<Vec<Value>> {
        let closed = closed(self.state, &tasks)?;
        tasks
            .into_iter()
            .zip(closed)
            .map(|(task, closed)| self.row(&self.job(task)?, closed))
            .collect()
    }

    fn row(&self, job: &Job, closed: bool) -> Result<Value> {
        let task = &job.task;
        let says = job.sentence();
        let ended = job.end().is_some();
        let report = match ended {
            true => self.state.store.agent_task_report(&task.id)?,
            false => None,
        };
        let (passed, of) = job.checks_passed();
        Ok(json!({
            "id": task.id,
            "agent": agent_json(&self.agents, task.agent_id.as_deref()),
            "line": asked_line(&task.request),
            "from": from(self.state, task, self.todos.get(&task.id), &self.agents),
            "state": state_word(job),
            "excerpt": (ended && !closed).then(|| excerpt(task, &says)).flatten(),
            "says": says,
            "report_closed": closed,
            "has_report": report.is_some(),
            "started": job.started,
            "finished": job.finished,
            "seconds": seconds(job),
            "waiting_ok": job.waits_for_ok(),
            "checks": (of > 0).then(|| json!({"passed": passed, "of": of})),
            "told": task.told,
        }))
    }
}

/// A PAGE OF AN AGENT'S TASKS (None: every agent's), newest first, and how
/// many there are of each. Call off the runtime.
pub fn list(
    state: &AppState,
    agent: Option<&str>,
    which: WorkState,
    before: Option<&WorkMark>,
    limit: usize,
) -> Result<Value> {
    let open = !state.store.vault_status().0;
    let page = state.store.agent_work(agent, which, open, before, limit)?;
    let counts = state.store.agent_work_counts(agent, open)?;
    let look = Look::new(state, page.open.iter().chain(&page.ended))?;
    Ok(json!({
        "open": look.rows(page.open)?,
        "tasks": look.rows(page.ended)?,
        "next": page.next.map(|m| format!("{},{}", m.finished, m.id)),
        "counts": {"now": counts.now, "finished": counts.finished,
                   "unfinished": counts.unfinished},
    }))
}

/// Where a page is to begin, as `next` said it.
pub fn mark(before: &str) -> Option<WorkMark> {
    let (finished, id) = before.split_once(',')?;
    chrono::DateTime::parse_from_rfc3339(finished).ok()?;
    Some(WorkMark {
        finished: finished.into(),
        id: id.into(),
    })
}

/// What one task's card says beside the task's own fields, which it also
/// closes when this viewer may not read what the run said.
pub fn add_to_card(state: &AppState, task: &AgentTaskRow, card: &mut Value) -> Result<()> {
    let look = Look::new(state, std::iter::once(task))?;
    let closed = closed(state, std::slice::from_ref(task))?[0];
    if closed {
        // the report, and all that could repeat it; what still waits for an
        // answer stays
        for field in ["result", "error", "brief", "inputs", "outputs"] {
            card["task"][field] = Value::Null;
        }
        if let Some(approvals) = card["approvals"].as_array_mut() {
            approvals.retain(|a| a["status"] == "pending");
        }
    }
    let job = look.job(task.clone())?;
    let mut row = look.row(&job, closed)?;
    for field in ["line", "from", "state", "says", "report_closed"] {
        card[field] = row[field].take();
    }
    card["times"] = json!({
        "created": task.created_at, "started": job.started, "finished": job.finished,
        "seconds": seconds(&job),
    });
    let report = state.store.agent_task_report(&task.id)?;
    card["report"] = json!(report.map(|r| json!({"episode": r.episode_id})));
    // a procedure is a script: no model, nothing to pay for
    let ran = job.started.is_some() && task.preset.as_deref() != Some(PRESET_PROCEDURE);
    card["cost"] = match look.open && ran {
        true => crate::budget::run_cost(state, &task.id)?,
        false => Value::Null,
    };
    card["todo"] = json!(look
        .todos
        .get(&task.id)
        .map(|t| json!({"id": t.id, "line": asked_line(&t.words)})));
    let mut next = Vec::new();
    if super::envelope::is_fetch(task) {
        for after in state.store.agent_tasks_chained_from(&task.id)? {
            if !look.open && state.store.agent_run_hidden(&after)? {
                continue;
            }
            let job = look.job(after)?;
            next.push(json!({
                "id": job.task.id,
                "agent": agent_json(&look.agents, job.task.agent_id.as_deref()),
                "line": asked_line(&job.task.request),
                "state": state_word(&job),
                "says": job.sentence(),
            }));
        }
    }
    card["next"] = json!(next);
    // the to-do's note went along: what it says is in the brief, inside its
    // own tags, and named among what the brief carries
    card["note_sent"] = json!(
        task.brief_labels.iter().any(|l| l.kind == "given_note")
            && task.brief.contains("<the_task_note>")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_beginning_is_cut_at_a_word_and_keeps_its_lines() {
        assert_eq!(beginning(" one\n- two ", 300), "one\n- two");
        assert_eq!(beginning("one\n- two three", 11), "one\n- two…");
        assert_eq!(beginning("one two three", 7), "one two…");
        assert_eq!(beginning(&"é".repeat(9), 5), "ééééé…");
    }

    #[test]
    fn test_a_mark_is_read_as_it_was_written() {
        let m = mark("2026-05-01T08:00:00Z,at_1").unwrap();
        assert_eq!(
            (m.finished.as_str(), m.id.as_str()),
            ("2026-05-01T08:00:00Z", "at_1")
        );
        assert!(mark("at_1").is_none() && mark("yesterday,at_1").is_none());
    }
}
