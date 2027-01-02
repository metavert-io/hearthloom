//! WHAT AGENTS TELL THE OWNER, read and added to (core `store/agent_log.rs`
//! keeps it, and writes the lines about a run itself).
//!
//! READ through `shown` alone, whoever asks — the page, an agent's card, the
//! CLI, Ask, an agent's or a connection's own lookups, a turn replayed, a
//! brief: what of each line this viewer may read NOW, decided from the state
//! of its run, report, to-do and labels (core `agent_log_standing`). A line
//! left out is left out before the limit, and never counted.
//!
//! ADDED TO by an agent through the MCP `tasks` tool (mode `tell`): decided
//! as its other writes to Hearthloom are, labelled with what its runs took
//! in, and capped. Only the server says who it is.
//!
//! NOTHING HERE SENDS ANYTHING: a line is kept, and shown to the owner.
//! `channels/` sends the lines on to the owner's own channel, if they have one.

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::{
    Actor, AgentLogRow, AgentRow, AgentTaskRow, AppReport, Comms, ContentLabel, LogFilter,
    LogStanding, NewTell, COMMS_MOMENTS, LOG_KEEP_DAYS, LOG_MOMENTS, LOG_NOTE, PRESET_PROCEDURE,
};
use hearthloom_core::{one_line, unseen};
use serde_json::{json, Value};

use super::clearance::KeyAccess;
use super::coordination;
use super::coordinator::line;
use super::looks::LineReader;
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

/// Who reads the lines.
#[derive(Clone, Copy)]
pub enum Viewer<'a> {
    /// Their page, card, CLI and Ask, with their vault as it is now.
    Owner,
    /// An agent, a connection, a restricted Ask — for its own lines too: a
    /// run's report can be kept from the agent that wrote it.
    Reader(&'a KeyAccess),
    /// A messaging channel of the owner's (`channels/`), by what they cleared
    /// it for: a reader that is also told of a line whose words it may not
    /// have, unless the line is put away.
    Channel(&'a KeyAccess),
}

/// What of a line may be read. The line itself, its moment and its agent,
/// always are.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub about: bool,
    pub text: bool,
    /// What whoever reads it takes with it (`carried`).
    pub labels: Vec<ContentLabel>,
}

/// WHAT OF EACH LINE THIS VIEWER MAY READ NOW, one answer per line. None: not
/// even that there is one. So it is for everyone but the owner with the vault
/// open while a run has ended and its report isn't here: it can turn out to be
/// the vault's (`LogStanding::settled`). If it never comes, that stays so, and
/// the open vault's page says why (`views`).
pub fn shown(state: &AppState, viewer: Viewer, rows: &[AgentLogRow]) -> Result<Vec<Option<Shown>>> {
    let reader = match viewer {
        Viewer::Owner => None,
        Viewer::Reader(access) | Viewer::Channel(access) => Some(LineReader::new(state, access)?),
    };
    let told = matches!(viewer, Viewer::Channel(_));
    let open = reader.is_none() && !state.store.vault_status().0;
    let standing = state.store.agent_log_standing(rows)?;
    rows.iter()
        .zip(standing)
        .map(|(row, stands)| {
            let (about, text) = match &reader {
                None if open || stands.owner => (true, true),
                Some(reader) if !reader.knows_of(row) => return Ok(None),
                Some(reader) if stands.others => reader.may_read(row, &stands.labels)?,
                Some(_) if told && stands.owner => (false, false),
                _ => return Ok(None),
            };
            Ok(Some(Shown {
                about,
                text,
                labels: carried(row, stands),
            }))
        })
        .collect()
}

/// What goes with a line's words: what they carry, its run's report, and the
/// line itself, so that they are asked about again (`LOG_WORDS`).
fn carried(row: &AgentLogRow, stands: LogStanding) -> Vec<ContentLabel> {
    let mut labels = stands.labels;
    labels.extend(stands.report);
    labels.push(ContentLabel::log_line(&row.id));
    labels
}

/// What the lines a `messages` result showed carry (`transcript_reads`): one
/// no longer kept can't be told.
pub fn labels_of_result(state: &AppState, result: &str, locked: bool) -> Vec<ContentLabel> {
    let lost = || ContentLabel::unlabeled("an agent's message no longer kept", locked);
    let mut labels = Vec::new();
    let mut rows = Vec::new();
    for id in shown_ids(result) {
        match state.store.agent_log_entry(&id) {
            Ok(Some(row)) => rows.push(row),
            _ => labels.push(lost()),
        }
    }
    match state.store.agent_log_standing(&rows) {
        Ok(standing) => labels.extend(
            rows.iter()
                .zip(standing)
                .flat_map(|(row, stands)| carried(row, stands)),
        ),
        Err(_) => labels.push(lost()),
    }
    labels
}

/// How far back one page looks for lines its viewer may see, and how far a
/// card does.
const LOOK_BACK: usize = 2000;
const CARD_LOOK_BACK: usize = 200;

/// The lines a viewer may see.
#[derive(Debug, Default)]
pub struct Page {
    pub rows: Vec<AgentLogRow>,
    pub more: bool,
    /// It stopped looking at its bound: there can be older ones.
    pub stopped: bool,
}

/// The lines the owner may see, newest first, going through at most
/// `look_back` of them while the vault is shut.
pub fn page(
    state: &AppState,
    which: &LogFilter,
    limit: usize,
    offset: usize,
    look_back: usize,
) -> Result<Page> {
    const WINDOW: usize = 200;
    let open = !state.store.vault_status().0;
    if open {
        let mut rows = state.store.agent_log(which, true, limit + 1, offset)?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        return Ok(Page {
            rows,
            more,
            stopped: false,
        });
    }
    let (mut seen, mut at, mut page) = (0, 0, Page::default());
    while at < look_back {
        // most often the first few are enough
        let window = if at == 0 {
            (offset + limit + 10).min(WINDOW)
        } else {
            WINDOW
        }
        .min(look_back - at);
        let rows = state.store.agent_log(which, false, window, at)?;
        let last = rows.len() < window;
        at += rows.len();
        let shown = shown(state, Viewer::Owner, &rows)?;
        for (row, _) in rows.into_iter().zip(shown).filter(|(_, s)| s.is_some()) {
            seen += 1;
            if seen <= offset {
                continue;
            }
            if page.rows.len() == limit {
                page.more = true;
                return Ok(page);
            }
            page.rows.push(row);
        }
        if last {
            return Ok(page);
        }
    }
    page.stopped = true;
    Ok(page)
}

/// Said beside a line only the open vault shows for want of its report.
const NO_REPORT_YET: &str =
    "The report of this run isn't here. Until it is, this message shows only while your vault is open.";

/// Lines as the owner reads them, each with what became of it in their
/// messaging channels.
fn views(state: &AppState, rows: &[AgentLogRow]) -> Result<Vec<Value>> {
    let mut went = crate::channels::deliveries(state, rows)?;
    let standing = state.store.agent_log_standing(rows)?;
    Ok(rows
        .iter()
        .zip(standing)
        .map(|(row, stands)| {
            let mut view = view(state, row, went.remove(&row.id).unwrap_or_default());
            view["only_open"] = json!((!stands.settled).then_some(NO_REPORT_YET));
            view
        })
        .collect())
}

/// A line as the owner reads it: characters they couldn't see are marked.
fn view(state: &AppState, row: &AgentLogRow, went: Vec<Value>) -> Value {
    // cut short: where the whole of it is. Only a run's end is its report's
    // words; a message sent to the owner is whole in the inbox
    let cut = row.text.ends_with('…');
    let whole = row
        .task
        .as_ref()
        .filter(|task| cut && row.id == format!("al_{task}_end"))
        .and_then(|task| state.store.agent_task_report(task).ok().flatten());
    let message = row
        .of
        .as_ref()
        .filter(|of| cut && of.starts_with("am_") && row.moment == LOG_NOTE);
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
    // being kept here is the line's own; the rest is read as it is now
    let mut delivery = row.delivery.as_array().cloned().unwrap_or_default();
    delivery.extend(went);
    json!({
        "id": row.id, "at": row.at, "waiting": waiting,
        "agent": {"id": row.agent, "name": unseen::reveal(&row.agent_name)},
        "task": row.task, "todo": row.todo, "thread": row.thread, "ref": row.of,
        "moment": row.moment, "label": moment_label(&row.moment),
        "about": unseen::reveal(&row.about),
        "text": unseen::reveal(&row.text),
        "hidden": unseen::count(&row.text),
        "report": whole.map(|r| r.episode_id),
        "message": message,
        "delivery": delivery,
    })
}

/// The newest line of one agent, for its card.
pub fn newest(state: &AppState, agent: &str) -> Result<Option<Value>> {
    let which = LogFilter {
        agent: Some(agent.into()),
        ..Default::default()
    };
    let rows = page(state, &which, 1, 0, CARD_LOOK_BACK)?.rows;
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
    let page = page(state, which, limit, offset, LOOK_BACK)?;
    Ok(json!({
        "messages": views(state, &page.rows)?,
        "next_offset": page.more.then_some(offset + limit),
        "stopped": page.stopped,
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
    // nothing else is asked: it starts nothing, and only the owner's own
    // choice sends it further, to the owner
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

/// The words of that section's tag.
pub(super) const TAG: &[&str] = &["your", "report"];

/// A task about to run is told how the owner wants its report written. Not
/// stored, as the inbox references aren't, and never for a fetch or a
/// procedure (nobody there writes a report). At the defaults nothing is
/// added.
pub fn with_comms(state: &AppState, agent: &AgentRow, mut task: AgentTaskRow) -> AgentTaskRow {
    if task.preset.as_deref() == Some(PRESET_PROCEDURE) {
        return task;
    }
    // what a brief quotes can't pass for this section, there or not
    task.brief = crate::fence::defuse_tag(&task.brief, TAG);
    if super::envelope::is_fetch(&task) {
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
            crate::fence::outside(&comms.note, TAG)
        ));
        // written before an agent could be told things (memory.rs)
        if !task.told.is_null() {
            asks.push_str("- Where <from_the_owner> says otherwise, that holds.\n");
        }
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
    let Page { rows, more, .. } = page(state, &which, 30, offset, LOOK_BACK)?;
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
        let left = room.saturating_sub(out.len() + 100);
        if item.len() > left {
            if shown > 0 {
                break;
            }
            // one is always shown, or `from` would never move on
            item.truncate(item.floor_char_boundary(left.max(80)));
            item.push_str("… (cut)");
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
