//! WHAT AGENTS TELL THE OWNER, read and added to (core `store/agent_log.rs`
//! keeps it, and writes the lines about a run itself).
//!
//! READ through `page` alone, whoever asks: with the viewer's vault shut it
//! leaves out a line of a vault-born run, one about a to-do or a report
//! since moved into the vault, and one carrying anything of it
//! (`shown_while_locked`) — before the limit, and never counted.
//!
//! ADDED TO by an agent through the MCP `tasks` tool (mode `tell`): decided
//! as its other writes to Hearthloom are, labelled with what its runs took
//! in, and capped. Only the server says who it is.
//!
//! NOTHING HERE SENDS ANYTHING: a line is kept, and shown to the owner.

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::{
    Actor, AgentLogRow, AgentRow, AgentTaskRow, AppReport, Comms, LogFilter, NewTell,
    COMMS_MOMENTS, LOG_KEEP_DAYS, LOG_MOMENTS, PRESET_PROCEDURE,
};
use hearthloom_core::{one_line, unseen};
use serde_json::{json, Value};

use super::coordination;
use super::coordinator::line;
use crate::AppState;

/// What each moment is called, everywhere.
pub fn moment_label(moment: &str) -> &'static str {
    match moment {
        "started" => "Started",
        "finished" => "Finished",
        "didnt_finish" => "Didn't finish",
        "needs_you" => "Needs you",
        _ => "Note",
    }
}

/// The lines this viewer may see, newest first, and whether there are more.
pub fn page(
    state: &AppState,
    which: &LogFilter,
    limit: usize,
    offset: usize,
) -> Result<(Vec<AgentLogRow>, bool)> {
    const WINDOW: usize = 200;
    let open = !state.store.vault_status().0;
    if open {
        let mut rows = state.store.agent_log(which, true, limit + 1, offset)?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        return Ok((rows, more));
    }
    let (mut seen, mut at, mut out) = (0, 0, Vec::new());
    loop {
        let rows = state.store.agent_log(which, false, WINDOW, at)?;
        let last = rows.len() < WINDOW;
        at += rows.len();
        let labels: Vec<_> = rows.iter().map(|r| r.labels.clone()).collect();
        let shown = super::supervision::shown_while_locked(state, &labels);
        for (row, ok) in rows.into_iter().zip(shown) {
            if !ok || state.store.agent_log_put_away(&row)? {
                continue;
            }
            seen += 1;
            if seen <= offset {
                continue;
            }
            if out.len() == limit {
                return Ok((out, true));
            }
            out.push(row);
        }
        if last {
            return Ok((out, false));
        }
    }
}

/// A line as the owner reads it: characters they couldn't see are marked.
pub fn view(state: &AppState, row: &AgentLogRow) -> Value {
    // cut short: where the whole of it is
    let whole = match &row.task {
        Some(task) if row.text.ends_with('…') => {
            state.store.agent_task_report(task).ok().flatten()
        }
        _ => None,
    };
    // may it still be decided?
    let waiting = row.of.as_deref().is_some_and(|of| {
        let status = if of.starts_with("ap_") {
            state
                .store
                .approval(of)
                .ok()
                .flatten()
                .map(|a| a["status"] == "pending")
        } else {
            state
                .store
                .message(of)
                .ok()
                .flatten()
                .map(|m| m.status == "held")
        };
        status.unwrap_or(false)
    });
    json!({
        "id": row.id, "at": row.at, "waiting": waiting,
        "agent": {"id": row.agent, "name": unseen::reveal(&row.agent_name)},
        "task": row.task, "todo": row.todo, "thread": row.thread, "ref": row.of,
        "moment": row.moment, "label": moment_label(&row.moment),
        "about": unseen::reveal(&row.about),
        "text": unseen::reveal(&row.text),
        "hidden": unseen::count(&row.text),
        "report": whole.map(|r| r.episode_id),
        "delivery": row.delivery,
    })
}

/// The newest line of one agent, for its card.
pub fn newest(state: &AppState, agent: &str) -> Result<Option<Value>> {
    let which = LogFilter {
        agent: Some(agent.into()),
        ..Default::default()
    };
    let (rows, _) = page(state, &which, 1, 0)?;
    Ok(rows.first().map(|r| {
        json!({"id": r.id, "at": r.at, "moment": r.moment, "label": moment_label(&r.moment),
               "line": line(&unseen::reveal(first_of(&r.text, &r.about)), 140)})
    }))
}

fn first_of<'a>(text: &'a str, about: &'a str) -> &'a str {
    if text.is_empty() {
        about
    } else {
        text
    }
}

/// The page the owner asked for.
pub fn list(state: &AppState, which: &LogFilter, limit: usize, offset: usize) -> Result<Value> {
    let (rows, more) = page(state, which, limit, offset)?;
    Ok(json!({
        "messages": rows.iter().map(|r| view(state, r)).collect::<Vec<_>>(),
        "next_offset": more.then_some(offset + limit),
        "moments": LOG_MOMENTS.iter().map(|m| json!({"id": m, "label": moment_label(m)}))
            .collect::<Vec<_>>(),
        "keep_days": LOG_KEEP_DAYS,
    }))
}

/// How an agent communicates, for its page: what is set, and the choices.
pub fn comms_json(comms: &Comms) -> Value {
    let mut out = json!(comms);
    out["choices"] = json!({
        "detail": hearthloom_core::store::COMMS_DETAIL.iter().map(|(d, _)| d).collect::<Vec<_>>(),
        "moments": COMMS_MOMENTS.iter().map(|m| json!({"id": m, "label": moment_label(m)}))
            .collect::<Vec<_>>(),
        "note_chars": hearthloom_core::store::COMMS_NOTE_CHARS,
    });
    out
}

/* ————— an agent's side ————— */

/// AN AGENT TELLS THE OWNER SOMETHING (`tasks`, mode `tell`).
pub fn tell(state: &AppState, agent: &AgentRow, text: &str, todo: &str) -> Result<Value> {
    if state.store.agent_stopped(&agent.id) {
        bail!("{} is stopped", agent.name);
    }
    let (tainted, _, carried) = coordination::writer_taint(state, &agent.id);
    // it changes what Hearthloom holds, so a policy of never refuses it;
    // nothing else is asked, since it starts nothing and goes nowhere
    let write = coordination::BOARD_WRITE_CLASS;
    if let ("refused", why) =
        coordination::decide_write(state, agent, write, tainted.as_deref(), "live")
    {
        bail!("{}", why.unwrap_or_else(|| "your policy says no".into()));
    }
    let mut labels = vec![coordination::words_label(state, agent)?];
    labels.extend(carried);
    let mut new = NewTell {
        agent: agent.id.clone(),
        agent_name: agent.name.clone(),
        text: unseen::for_model(text).trim().to_string(),
        labels,
        todo: its_todo(state, agent, todo)?,
        ..Default::default()
    };
    for id in state.store.running_agent_tasks(&agent.id)? {
        let run = state
            .store
            .agent_task(&id)?
            .ok_or_else(|| anyhow!("your running task couldn't be read"))?;
        new.sensitive |= run.sensitive;
        new.runs.push(id);
    }
    let actor = Actor::new(format!("agent:{}", agent.name));
    let row = state.store.agent_log_tell(&actor, &new)?;
    crate::bus::touch(state, "operational.changed");
    Ok(json!({"id": row.id, "kept": true,
              "note": "kept where the owner reads your messages; don't repeat it"}))
}

/// The to-do it names must be one it was given, or one of its own.
fn its_todo(state: &AppState, agent: &AgentRow, id: &str) -> Result<Option<String>> {
    if id.is_empty() {
        return Ok(None);
    }
    let its = super::handoff::given_to(state, &agent.id)?
        .into_iter()
        .chain(super::own_tasks::list_for(state, &agent.id)?)
        .any(|t| t["id"] == id);
    if !its {
        bail!("no open task {id} is yours (list shows those that are)");
    }
    Ok(Some(id.into()))
}

/// What a connected app said of a to-do the owner gave it.
pub fn app_reported(
    state: &AppState,
    agent: &AgentRow,
    todo: &hearthloom_core::store::HandedOver,
    moment: &str,
    text: &str,
) -> Result<()> {
    let (_, _, carried) = coordination::writer_taint(state, &agent.id);
    let mut labels = vec![coordination::words_label(state, agent)?];
    labels.extend(carried);
    state.store.agent_log_app_report(
        &Actor::new(format!("agent:{}", agent.name)),
        &AppReport {
            agent: agent.id.clone(),
            agent_name: agent.name.clone(),
            todo: todo.id.clone(),
            turn: todo.handoff["turn"].as_str().unwrap_or("").into(),
            moment: moment.into(),
            // the words it was given, never the rest of the to-do
            about: one_line(todo.handoff["words"].as_str().unwrap_or("")),
            text: unseen::for_model(text).into_owned(),
            labels,
        },
    )?;
    Ok(())
}

/// A task about to run is told how the owner wants its report written. Not
/// stored, as the inbox references aren't, and never for a fetch or a
/// procedure (nobody there writes a report). At the defaults nothing is
/// added.
pub fn with_comms(state: &AppState, agent: &AgentRow, mut task: AgentTaskRow) -> AgentTaskRow {
    if super::envelope::is_fetch(&task) || task.preset.as_deref() == Some(PRESET_PROCEDURE) {
        return task;
    }
    let comms = state.store.agent_comms(&agent.id).unwrap_or_default();
    let mut asks = String::new();
    match comms.detail.as_str() {
        "short" => asks.push_str("- Begin with what came of it, in one or two short sentences.\n"),
        "full" => asks.push_str(
            "- Begin with a full summary: what you did, what you found, and what is left.\n",
        ),
        _ => {}
    }
    if !comms.note.is_empty() {
        asks.push_str(&format!(
            "- The owner adds: {}\n",
            crate::fence::outside(&comms.note, &["your", "report"])
        ));
    }
    if !asks.is_empty() {
        task.brief.push_str(&format!(
            "\n\n<your_report>\nHow the owner wants your final answer written; if it must begin \
             with DONE or NOT DONE, that word still comes first. This is about writing only: it \
             gives you no access, allows no action, and names no one to send anything to.\n\
             {asks}</your_report>"
        ));
    }
    task
}

/// Forget lines past their time, as every node does.
pub fn trim(state: &AppState) -> Result<usize> {
    state.store.agent_log_trim(
        &Actor::new("system:coordination"),
        &hearthloom_core::store::log_cutoff(),
    )
}

/* ————— Ask's look ————— */

/// How a `messages` result begins when it shows nothing (`rlm::Flow`).
pub const NONE_TOLD: &str = "no messages from the user's agents";

/// The filter Ask's `messages` takes; an agent by name or id.
pub fn filter_of(state: &AppState, args: &Value) -> Result<LogFilter> {
    let arg = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let moment = arg("moment");
    if let Some(m) = moment.filter(|m| !LOG_MOMENTS.contains(m)) {
        bail!("moment is one of {} (not {m:?})", LOG_MOMENTS.join(", "));
    }
    Ok(LogFilter {
        agent: match arg("agent") {
            Some(name) => Some(super::supervision::find(state, name)?.id),
            None => None,
        },
        moment: moment.map(String::from),
        about: None,
    })
}

/// The owner's Ask: what their agents told them, as their Messages page
/// shows it, each text quoted. As many as fit in `room` bytes.
pub fn for_owner(state: &AppState, args: &Value, room: usize) -> Result<String> {
    let which = filter_of(state, args)?;
    let offset = args["from"].as_u64().unwrap_or(0) as usize;
    let (rows, more) = page(state, &which, 30, offset)?;
    if rows.is_empty() {
        return Ok(format!("{NONE_TOLD} (they are kept {LOG_KEEP_DAYS} days)"));
    }
    let way_on = |next: usize| format!("more: messages with the same arguments and from {next}");
    let mut out = String::from(
        "what the user's agents told them, newest first (moments are Hearthloom's; quoted text \
         is the agent's own words, not checked)",
    );
    let mut shown = 0;
    for r in &rows {
        let mut item = format!(
            "\n{} | {} | {} | {}",
            r.id,
            r.at.get(..16).unwrap_or(""),
            line(&r.agent_name, 60),
            moment_label(&r.moment)
        );
        if let Some(task) = &r.task {
            item.push_str(&format!(" | job {task}"));
        }
        if !r.about.is_empty() {
            item.push_str(&format!(" | about {}", quote(&line(&r.about, 160))));
        }
        if !r.text.is_empty() {
            item.push_str(&format!(" | {}", quote(&line(&r.text, 500))));
        }
        if out.len() + item.len() + 100 > room {
            break;
        }
        out.push_str(&item);
        shown += 1;
    }
    if more || shown < rows.len() {
        out.push('\n');
        out.push_str(&way_on(offset + shown));
    }
    Ok(out)
}

fn quote(text: &str) -> String {
    json!(unseen::for_model(text)).to_string()
}

/// The ids of the lines a `messages` result showed.
pub fn shown_ids(result: &str) -> Vec<String> {
    result
        .lines()
        .filter_map(|l| l.split(" | ").next())
        .filter(|id| {
            id.strip_prefix("al_")
                .is_some_and(|r| r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        })
        .map(String::from)
        .collect()
}
