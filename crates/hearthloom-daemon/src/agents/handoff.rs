//! A TO-DO HANDED TO AN AGENT (v85): the owner gives a Desk task to an agent
//! of their choice, or lets Ask choose one. Nothing new runs: the hand-over
//! makes an agent task and `hand_over` decides it exactly as any other — the
//! agent's rules, its approvals, the daily limit. The to-do keeps what became
//! of it (`tasks.handoff`): who it was given to (`ask` or an agent's id),
//! when, the ask and the agent task. It never completes the to-do: the owner
//! reads the result and ticks it off.
//!
//! The words handed over are the ones the owner saw and could edit in the
//! dialog, so they are the owner's words whoever wrote the to-do.

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::{Actor, AgentRow, ContentLabel, TaskRow};
use serde_json::{json, Value};

use crate::AppState;

/// The choice that isn't an agent: Ask picks one.
pub const ASK: &str = "ask";

/// The longest request a hand-over takes (what an agent task keeps of it).
const REQUEST_CHARS: usize = 4000;

/// How long an ask may take to choose before the to-do says it didn't finish
/// (a restart in between leaves nothing to say so).
const CHOOSING_MINUTES: i64 = 15;

/// Why the owner can't give this agent work now. "Ask may use" is not asked:
/// the owner named the agent, as with a standing order.
fn cannot_take(state: &AppState, agent: &AgentRow) -> Option<String> {
    if super::is_connected_app(agent) {
        return Some(super::connected_app_takes_no_work(agent));
    }
    if state.store.agent_stopped(&agent.id) {
        return Some("Stopped. Start it again on the Agents page.".into());
    }
    if !agent.enabled {
        return Some("Switched off on the Agents page.".into());
    }
    None
}

/// Where a handed-over to-do stands, from its agent task: one word the Desk
/// shows, and the agent it is with.
fn standing(state: &AppState, handoff: &Value, agents: &[(AgentRow, String)]) -> Result<Value> {
    let mut out = json!({
        "to": handoff["to"], "at": handoff["at"], "ask_id": handoff["ask_id"],
        "job": handoff["job"], "agent": null, "agent_id": null,
    });
    let Some(job) = handoff["job"].as_str() else {
        let old = handoff["at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_none_or(|at| {
                chrono::Utc::now().signed_duration_since(at)
                    > chrono::Duration::minutes(CHOOSING_MINUTES)
            });
        let said = handoff["state"].as_str().unwrap_or("choosing");
        out["state"] = json!(if said == "choosing" && old {
            "failed"
        } else {
            said
        });
        return Ok(out);
    };
    let Some(task) = state.store.agent_task(job)? else {
        out["state"] = json!("given"); // its row hasn't reached this node yet
        return Ok(out);
    };
    if let Some((agent, _)) = agents
        .iter()
        .find(|(a, _)| Some(&a.id) == task.agent_id.as_ref())
    {
        out["agent"] = json!(agent.name);
    }
    out["agent_id"] = json!(task.agent_id);
    out["state"] = json!(match task.status.as_str() {
        _ if task.agent_id.is_none() => "no_agent",
        "proposed" | "queued" | "running"
            if state
                .store
                .task_approvals(&task.id)?
                .iter()
                .any(|a| a["status"] == "pending") =>
            "needs_you",
        "proposed" => "queued",
        other => other,
    });
    Ok(out)
}

/// Is it still being worked on (so it can't be given again)?
fn under_way(standing: &Value) -> bool {
    matches!(
        standing["state"].as_str(),
        Some("choosing" | "given" | "needs_you" | "queued" | "running")
    )
}

/// What the dialog and the Desk's rows need: the agents and whether each can
/// take work, whether Ask can choose, the owner's last choice, and where every
/// handed-over to-do stands. An agent's role shows only with the vault open,
/// as on the Agents page.
pub fn view(state: &AppState) -> Result<Value> {
    let agents = super::all_agents(state);
    let open = !state.store.vault_status().0;
    let listed: Vec<Value> = agents
        .iter()
        .filter(|(a, _)| !super::is_connected_app(a))
        .map(|(a, node)| {
            let role = open
                .then(|| state.store.agent_charter(&a.id).ok())
                .flatten()
                .map(|c| c.role)
                .filter(|r| !r.trim().is_empty());
            json!({"id": a.id, "name": a.name, "node": node, "role": role,
                   "cannot": cannot_take(state, a)})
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
    let kept = state.store.task_handoffs(300)?;
    // newest first: the last thing the owner chose
    let last = kept.first().map(|(_, h)| h["to"].clone());
    let mut tasks = serde_json::Map::new();
    for (id, handoff) in &kept {
        tasks.insert(id.clone(), standing(state, handoff, &agents)?);
    }
    Ok(json!({"agents": listed, "ask": {"cannot": ask_cannot}, "last": last, "tasks": tasks}))
}

/// The to-do and the words to hand over, checked: it is open, and not already
/// with an agent.
fn ready(state: &AppState, task_id: &str, request: &str) -> Result<(TaskRow, String)> {
    let request = request.trim();
    if request.is_empty() {
        bail!("say what the agent should do");
    }
    if request.chars().count() > REQUEST_CHARS {
        bail!("that's too long to hand over: keep it under {REQUEST_CHARS} characters");
    }
    let task = state
        .store
        .task(task_id)?
        .ok_or_else(|| anyhow!("no such task"))?;
    if !matches!(task.status.as_str(), "open" | "backlog") {
        bail!("only an open task can be given to an agent");
    }
    if let Some(kept) = state.store.task_handoff(task_id)? {
        let now = standing(state, &kept, &super::all_agents(state))?;
        if under_way(&now) {
            bail!(
                "this task is already with {}",
                now["agent"].as_str().unwrap_or("Ask")
            );
        }
    }
    Ok((task, request.to_string()))
}

fn keep(state: &AppState, task_id: &str, handoff: &Value) -> Result<()> {
    state
        .store
        .set_task_handoff(&Actor::new("human:dashboard"), task_id, handoff)?;
    crate::bus::touch(state, "operational.changed");
    Ok(())
}

/// Give it to the agent the owner chose (its id, or a name only one has).
/// Claimed as `read`: a harness that shows Hearthloom each action has every
/// further one judged as it comes, and for the others `dispatch_classes`
/// judges the send on everything they can do.
pub fn give(state: &AppState, task_id: &str, wanted: &str, request: &str) -> Result<Value> {
    let (_, request) = ready(state, task_id, request)?;
    let agents: Vec<AgentRow> = super::all_agents(state)
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    let named: Vec<&AgentRow> = match agents.iter().find(|a| a.id == wanted.trim()) {
        Some(a) => vec![a],
        None => agents
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(wanted.trim()))
            .collect(),
    };
    let agent = match named.as_slice() {
        [one] => *one,
        [] => bail!("no agent {wanted:?}"),
        _ => bail!("more than one agent is called {wanted:?}: give its id"),
    };
    if let Some(why) = cannot_take(state, agent) {
        bail!("{}: {why}", agent.name);
    }
    let actor = Actor::new("human:dashboard");
    let job = state.store.create_agent_task_labelled(
        &actor,
        None,
        Some(&agent.id),
        &request,
        &request,
        &["read".into()],
        None,
        false,
        &[],
        None,
        &[ContentLabel::owner_words(&request)],
    )?;
    keep(
        state,
        task_id,
        &json!({"to": agent.id, "at": hearthloom_core::time::now_utc(), "job": job.id}),
    )?;
    let card = super::hand_over(state, &actor, agent, &job, false)?;
    super::kick();
    crate::bus::touch(state, "operational.changed");
    Ok(card)
}

/// Ask is to choose: the to-do says so, and the question to ask comes back.
/// It starts with the owner's words, since an agent may be told it as is.
pub fn ask_begins(state: &AppState, task_id: &str, request: &str) -> Result<String> {
    if let Some(why) = view(state)?["ask"]["cannot"].as_str() {
        bail!("{why}");
    }
    let (_, request) = ready(state, task_id, request)?;
    keep(
        state,
        task_id,
        &json!({"to": ASK, "at": hearthloom_core::time::now_utc(), "state": "choosing"}),
    )?;
    Ok(format!(
        "{request}\n\n(This is a task from my Desk. Hand it to whichever of my agents fits it best.)"
    ))
}

/// What the ask came to: a hand-off (its agent task), an answer or question
/// instead, or a failure.
pub fn ask_ended(
    state: &AppState,
    task_id: &str,
    ask_id: Option<&str>,
    job: Option<&str>,
    ok: bool,
) {
    let handoff = json!({
        "to": ASK, "at": hearthloom_core::time::now_utc(), "ask_id": ask_id, "job": job,
        "state": if !ok { "failed" } else if job.is_some() { "given" } else { "answered" },
    });
    if let Err(err) = keep(state, task_id, &handoff) {
        tracing::warn!("a to-do's hand-over by Ask wasn't recorded: {err:#}");
    }
}
