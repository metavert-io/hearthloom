//! WHAT AGENTS TELL THE OWNER (v88, `agent_log`): one line per moment of an
//! agent's work, kept here and synced; and how each agent is asked to
//! communicate (`governance.comms`).
//!
//! WHO WRITES WHAT. That a run started, finished, didn't finish or needs an
//! OK is written by Hearthloom, in the transaction that changes the status
//! (`log_task`, `log_approval`), never on the agent's word. The words beside
//! it are the start of the run's own report: no model is asked again. An
//! agent adds a line itself (`agent_log_tell`) only as a `note`.
//!
//! ONCE PER EVENT: a line's id is made from what it is about
//! (`al_<task>_started`, `al_<task>_end`, `al_<approval>`), so a restart, a
//! second write or another node's copy is the same line. A run that ended
//! differently on two nodes has one `_end` line, settled by the task's own
//! stamp as the task is. Nothing is written when a peer's page is applied:
//! the node where the status changed writes, and the line travels on its own
//! leg.
//!
//! A TABLE OF ITS OWN, not rows of `agent_messages`: those are an inbox
//! (unread, held, answered), and a node not yet upgraded would show each
//! line there as unread mail.
//!
//! `delivery` says where a line went, one entry per channel (`{channel,
//! state, why?}`; `sent | waiting | failed` are for channels to come). Today
//! it is always `KEPT_HERE`: nothing here sends anything anywhere.
//!
//! BOUNDED: `LOG_KEEP_DAYS`, by the same rule on every node (a line past it
//! is not taken from a peer either), `LOG_TEXT_CHARS`, and the caps on what
//! an agent adds, checked in the transaction that adds it.

use anyhow::{anyhow, bail, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::agents::{row_to_task, TASK_COLS};
use super::charters::{takes_stamp, valid_stamp};
use super::clearance::{agent_id_shaped, governance_row_for};
use super::coordination::MessageRow;
use super::{record_mutation, Actor, AgentTaskRow, Clearance, ContentLabel, Store, PRESET_FETCH};
use crate::one_line;
use crate::time::now_utc;

/// How long a line is kept: as long as a message between agents is. The
/// whole report stays with its run.
pub const LOG_KEEP_DAYS: i64 = super::MESSAGE_KEEP_DAYS;
/// The longest text kept in one line.
pub const LOG_TEXT_CHARS: usize = 4000;
/// The longest an agent may add itself, and how many: while its present runs
/// are going, and in any 24 hours.
pub const TELL_CHARS: usize = 1000;
pub const TELLS_A_RUN: usize = 5;
pub const TELLS_A_DAY: usize = 20;
/// The owner's note on how an agent communicates.
pub const COMMS_NOTE_CHARS: usize = 600;

const ABOUT_CHARS: usize = 200;
const NAME_CHARS: usize = 80;

/// The moments of a run, as told, and the one an agent makes itself.
pub const LOG_MOMENTS: &[&str] = &["started", "finished", "didnt_finish", "needs_you", LOG_NOTE];
pub const LOG_NOTE: &str = "note";
/// Which of them the owner chooses: a note is always kept.
pub const COMMS_MOMENTS: &[&str] = &["started", "finished", "didnt_finish", "needs_you"];
/// How much of a report a line keeps, in characters.
pub const COMMS_DETAIL: &[(&str, usize)] =
    &[("short", 280), ("normal", 1000), ("full", LOG_TEXT_CHARS)];

/// Lines from before this are deleted, and never taken from a peer.
pub fn log_cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(LOG_KEEP_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn kept_here() -> Value {
    json!([{"channel": "hearthloom", "state": "kept"}])
}

/// The word an agent's answer begins with: DONE, NOT DONE, or neither (a
/// question, nothing at all), however it dressed it.
pub fn says_done(result: Option<&str>) -> Option<bool> {
    marker(result.unwrap_or("")).map(|(done, _)| done)
}

/// The marker an answer begins with, and what follows it.
fn marker(text: &str) -> Option<(bool, &str)> {
    let words = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    for (word, done) in [("NOT DONE", false), ("DONE", true)] {
        let Some(head) = words.get(..word.len()) else {
            continue;
        };
        let rest = &words[word.len()..];
        if head.eq_ignore_ascii_case(word) && !rest.starts_with(char::is_alphanumeric) {
            return Some((done, rest));
        }
    }
    None
}

/// The first `most` characters, saying when there is more.
fn cut(text: &str, most: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= most {
        return text.to_string();
    }
    let kept: String = text.chars().take(most).collect();
    format!("{}…", kept.trim_end())
}

/// A report as a line keeps it: without the word it begins with, which the
/// moment says.
fn report_words(text: &str, most: usize) -> String {
    let Some((_, rest)) = marker(text) else {
        return cut(text, most);
    };
    let rest =
        rest.trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '(' | '['));
    // it begins the line now
    let mut rest = rest.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    cut(&first.chain(rest).collect::<String>(), most)
}

/// What an approval asks, in a line. A command is shown as it would run.
pub(super) fn approval_words(kind: &str, summary: &str, detail: &Value) -> String {
    if kind == "dispatch" {
        return "It needs your OK before it starts.".into();
    }
    let asks = match detail["input"]["command"].as_str() {
        Some(command) => format!("It asks to run: {}", one_line(command)),
        None => format!("It asks to: {}", one_line(summary)),
    };
    cut(&asks, TELL_CHARS)
}

/* ————— how an agent communicates ————— */

/// What the owner asked of an agent's messages. It says how to write and
/// which moments are kept; it allows nothing and names no one to write to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Comms {
    /// One of `COMMS_DETAIL`.
    pub detail: String,
    /// Of `COMMS_MOMENTS`, in their order.
    pub moments: Vec<String>,
    /// On style, and what to always include: the owner's words.
    pub note: String,
}

impl Default for Comms {
    fn default() -> Self {
        Comms {
            detail: "normal".into(),
            moments: ["finished", "didnt_finish", "needs_you"]
                .map(String::from)
                .to_vec(),
            note: String::new(),
        }
    }
}

impl Comms {
    /// As stored; what this build can't read is the default.
    pub fn from_stored(raw: &str) -> Self {
        let mut c: Comms = serde_json::from_str(raw).unwrap_or_default();
        if !COMMS_DETAIL.iter().any(|(d, _)| *d == c.detail) {
            c.detail = Comms::default().detail;
        }
        c.moments = in_order(&c.moments);
        c.note = c.note.trim().chars().take(COMMS_NOTE_CHARS).collect();
        c
    }

    /// The owner's change over this: only what `changes` names.
    pub fn merged(&self, changes: &Value) -> Result<Self> {
        let fields = changes
            .as_object()
            .ok_or_else(|| anyhow!("say what to change: detail, moments, note"))?;
        let mut next = self.clone();
        for (key, value) in fields {
            match key.as_str() {
                "detail" => {
                    let levels: Vec<&str> = COMMS_DETAIL.iter().map(|(d, _)| *d).collect();
                    next.detail = value
                        .as_str()
                        .filter(|d| levels.contains(d))
                        .ok_or_else(|| anyhow!("detail is one of {}", levels.join(", ")))?
                        .into();
                }
                "moments" => {
                    let wrong =
                        || anyhow!("moments is a list of any of {}", COMMS_MOMENTS.join(", "));
                    let named: Vec<String> =
                        serde_json::from_value(value.clone()).map_err(|_| wrong())?;
                    if named.iter().any(|m| !COMMS_MOMENTS.contains(&m.as_str())) {
                        return Err(wrong());
                    }
                    next.moments = in_order(&named);
                }
                "note" => {
                    let note = value
                        .as_str()
                        .ok_or_else(|| anyhow!("note is text"))?
                        .trim();
                    if note.chars().count() > COMMS_NOTE_CHARS {
                        bail!("keep the note under {COMMS_NOTE_CHARS} characters");
                    }
                    next.note = note.into();
                }
                other => bail!("there is nothing called {other:?} here: detail, moments, note"),
            }
        }
        Ok(next)
    }

    fn keeps(&self, moment: &str) -> bool {
        moment == LOG_NOTE || self.moments.iter().any(|m| m == moment)
    }

    fn chars(&self) -> usize {
        COMMS_DETAIL
            .iter()
            .find(|(d, _)| *d == self.detail)
            .map_or(LOG_TEXT_CHARS, |(_, n)| *n)
    }
}

fn in_order(named: &[String]) -> Vec<String> {
    COMMS_MOMENTS
        .iter()
        .filter(|m| named.iter().any(|n| n == *m))
        .map(|m| m.to_string())
        .collect()
}

fn comms_in(conn: &Connection, agent_id: &str) -> Result<Comms> {
    let raw: Option<Option<String>> = conn
        .query_row(
            "SELECT comms FROM governance WHERE id = ?1",
            [agent_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .flatten()
        .map(|raw| Comms::from_stored(&raw))
        .unwrap_or_default())
}

/// ITS OWN LAST-WRITER-WINS (the stop's and `sees_lww`'s rules): taken when
/// newer than what is held by `comms_at`; an equal stamp goes to the greater
/// stored form, so every node keeps the same one. The row must exist.
pub(crate) fn comms_lww(conn: &Connection, agent_id: &str, raw: &str, at: &str) -> Result<usize> {
    let held: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT comms, comms_at FROM governance WHERE id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((held, held_at)) = held else {
        return Ok(0);
    };
    if !takes_stamp(at) {
        return Ok(0);
    }
    let held_at = held_at.filter(|h| valid_stamp(h));
    let newer = match (held.as_deref(), held_at.as_deref()) {
        (Some(held), Some(held_at)) => (at, raw) > (held_at, held),
        _ => true,
    };
    if !newer {
        return Ok(0);
    }
    Ok(conn.execute(
        "UPDATE governance SET comms = ?2, comms_at = ?3 WHERE id = ?1",
        rusqlite::params![agent_id, raw, at],
    )?)
}

/* ————— the lines ————— */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentLogRow {
    pub id: String,
    /// When it happened.
    pub at: String,
    pub agent: String,
    pub agent_name: String,
    /// The run it is about (`at_…`), and the to-do that run was for (`tk_…`,
    /// or `ao_…` for one an agent made).
    pub task: Option<String>,
    pub todo: Option<String>,
    /// One of `LOG_MOMENTS`.
    pub moment: String,
    /// What it is about, one line, in Hearthloom's words or the owner's.
    pub about: String,
    /// The text as it was given: the start of the report, why it didn't
    /// finish, what the OK is for, or what the agent wrote. "" = none.
    pub text: String,
    /// What the text carries, as a message's labels do.
    pub labels: Vec<ContentLabel>,
    /// From a run born of a vault-open ask: shown with the vault open.
    pub sensitive: bool,
    /// Where it went (module comment).
    pub delivery: Value,
    /// What a reply to it belongs to: a message's thread, else the run.
    pub thread: String,
    /// The approval (`ap_…`) or message (`am_…`) it stands for.
    #[serde(rename = "ref")]
    pub of: Option<String>,
    pub updated_at: String,
}

const COLS: &str = "id, at, agent, agent_name, task, todo, moment, about, text, labels, \
     sensitive, delivery, thread, ref, updated_at";

/// Labels that can't be read, or none at all, reach no one but the owner
/// with the vault open: an unlabelled read of unknown area.
fn or_unlabeled(labels: Option<Vec<ContentLabel>>) -> Vec<ContentLabel> {
    labels.filter(|l| !l.is_empty()).unwrap_or_else(|| {
        vec![ContentLabel::unlabeled(
            "what an agent told the owner (what it carries couldn't be read)",
            false,
        )]
    })
}

fn row_to_log(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentLogRow> {
    let labels: String = r.get(9)?;
    let delivery: String = r.get(11)?;
    Ok(AgentLogRow {
        id: r.get(0)?,
        at: r.get(1)?,
        agent: r.get(2)?,
        agent_name: r.get(3)?,
        task: r.get(4)?,
        todo: r.get(5)?,
        moment: r.get(6)?,
        about: r.get(7)?,
        text: r.get(8)?,
        labels: or_unlabeled(serde_json::from_str(&labels).ok()),
        sensitive: r.get::<_, i64>(10)? != 0,
        delivery: serde_json::from_str(&delivery).unwrap_or_else(|_| json!([])),
        thread: r.get(12)?,
        of: r.get(13)?,
        updated_at: r.get(14)?,
    })
}

fn entry_in(conn: &Connection, id: &str) -> Result<Option<AgentLogRow>> {
    conn.query_row(
        &format!("SELECT {COLS} FROM agent_log WHERE id = ?1"),
        [id],
        row_to_log,
    )
    .optional()
    .map_err(Into::into)
}

/// `or`: what a line already there does — IGNORE it (this event was told),
/// or REPLACE it (a peer's newer copy).
fn put(conn: &Connection, or: &str, row: &AgentLogRow) -> Result<bool> {
    Ok(conn.execute(
        &format!(
            "INSERT OR {or} INTO agent_log ({COLS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
        ),
        rusqlite::params![
            row.id,
            row.at,
            row.agent,
            row.agent_name,
            row.task,
            row.todo,
            row.moment,
            row.about,
            row.text,
            serde_json::to_string(&row.labels)?,
            row.sensitive as i64,
            row.delivery.to_string(),
            row.thread,
            row.of,
            row.updated_at,
        ],
    )? > 0)
}

/// Tell one event, once, unless the owner turned its moment off.
fn tell(conn: &Connection, actor: &Actor, row: &AgentLogRow) -> Result<bool> {
    if !agent_id_shaped(&row.agent)
        || !comms_in(conn, &row.agent)?.keeps(&row.moment)
        || !put(conn, "IGNORE", row)?
    {
        return Ok(false);
    }
    record_mutation(
        conn,
        actor,
        "agent_logged",
        &format!("agent_logged:{}", row.id),
        &json!({"id": row.id, "agent": row.agent, "moment": row.moment}),
    )?;
    Ok(true)
}

fn name_in(conn: &Connection, agent: &str) -> Result<String> {
    let name: Option<String> = conn
        .query_row(
            "SELECT name FROM (SELECT 0 AS n, name FROM agents WHERE id = ?1
                 UNION ALL SELECT 1, name FROM agent_directory WHERE agent_id = ?1)
             ORDER BY n LIMIT 1",
            [agent],
            |r| r.get(0),
        )
        .optional()?;
    Ok(cut(
        &one_line(&name.unwrap_or_else(|| "an agent".into())),
        NAME_CHARS,
    ))
}

/// The to-do a run is for: the owner's, or one an agent made.
fn todo_in(conn: &Connection, task: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT id FROM agent_todos WHERE job = ?1
         UNION ALL
         SELECT id FROM tasks WHERE handoff IS NOT NULL
             AND CASE WHEN json_valid(handoff) THEN json_extract(handoff, '$.job') END = ?1
         LIMIT 1",
        [task],
        |r| r.get(0),
    )
    .optional()
    .map_err(Into::into)
}

/// What a run's report carries: its agent's words, under the clearance it
/// holds, and everything the run was given, read or brought back.
fn labels_of(conn: &Connection, task: &AgentTaskRow, agent: &str) -> Result<Vec<ContentLabel>> {
    let raw: Option<Option<String>> = conn
        .query_row(
            "SELECT clearance FROM governance WHERE id = ?1",
            [agent],
            |r| r.get(0),
        )
        .optional()?;
    let clearance = raw
        .flatten()
        .map_or_else(Clearance::nothing, |raw| Clearance::from_stored(&raw));
    let mut labels = vec![ContentLabel::agent_wrote(
        agent,
        &name_in(conn, agent)?,
        &clearance,
    )];
    for label in [&task.taint_labels, &task.brief_labels, &task.output_labels]
        .into_iter()
        .flatten()
    {
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    Ok(labels)
}

fn line_of(
    conn: &Connection,
    task: &AgentTaskRow,
    agent: &str,
    id: String,
    moment: &str,
    at: String,
) -> Result<AgentLogRow> {
    Ok(AgentLogRow {
        id,
        agent: agent.into(),
        agent_name: name_in(conn, agent)?,
        task: Some(task.id.clone()),
        todo: todo_in(conn, &task.id)?,
        moment: moment.into(),
        about: cut(&one_line(&task.request), ABOUT_CHARS),
        text: String::new(),
        labels: labels_of(conn, task, agent)?,
        sensitive: task.sensitive,
        delivery: kept_here(),
        thread: task.id.clone(),
        of: None,
        updated_at: at.clone(),
        at,
    })
}

/// A RUN'S STATUS CHANGED from `before` to what is stored: tell it. Called
/// in the transaction of every change of it. A run that never started and
/// was cancelled isn't told: nothing was done, and whoever cancelled it
/// knows.
pub(super) fn log_task(conn: &Connection, actor: &Actor, id: &str, before: &str) -> Result<()> {
    let Some((task, started, finished)) = conn
        .query_row(
            &format!("SELECT {TASK_COLS}, started_at, finished_at FROM agent_tasks WHERE id = ?1"),
            [id],
            |r| {
                Ok((
                    row_to_task(r)?,
                    r.get::<_, Option<String>>("started_at")?,
                    r.get::<_, Option<String>>("finished_at")?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let Some(agent) = task.agent_id.clone().filter(|_| task.status != before) else {
        return Ok(());
    };
    let moment = match task.status.as_str() {
        "running" => "started",
        "done" if says_done(task.result.as_deref()) == Some(false) => "didnt_finish",
        "done" => "finished",
        "failed" | "refused" => "didnt_finish",
        "cancelled" if started.is_some() => "didnt_finish",
        _ => return Ok(()),
    };
    let (part, at) = if moment == "started" {
        ("started", started)
    } else {
        ("end", finished)
    };
    let mut row = line_of(
        conn,
        &task,
        &agent,
        format!("al_{id}_{part}"),
        moment,
        at.unwrap_or_else(|| task.updated_at.clone()),
    )?;
    row.updated_at = task.updated_at.clone();
    // what a fetch brought back is for the run that asked for it
    if part == "end" && task.preset.as_deref() != Some(PRESET_FETCH) {
        let filled = |t: &Option<String>| t.clone().filter(|t| !t.trim().is_empty());
        let words = if task.status == "done" {
            filled(&task.result).or_else(|| filled(&task.error))
        } else {
            filled(&task.error).or_else(|| filled(&task.result))
        };
        row.text = report_words(&words.unwrap_or_default(), comms_in(conn, &agent)?.chars());
    }
    tell(conn, actor, &row)?;
    Ok(())
}

/// An approval began to wait for the owner.
pub(super) fn log_approval(
    conn: &Connection,
    actor: &Actor,
    task_id: &str,
    approval: &str,
    text: String,
    at: &str,
) -> Result<()> {
    let task = conn
        .query_row(
            &format!("SELECT {TASK_COLS} FROM agent_tasks WHERE id = ?1"),
            [task_id],
            row_to_task,
        )
        .optional()?;
    let Some((task, agent)) = task.and_then(|t| t.agent_id.clone().map(|a| (t, a))) else {
        return Ok(());
    };
    let mut row = line_of(
        conn,
        &task,
        &agent,
        format!("al_{approval}"),
        "needs_you",
        at.into(),
    )?;
    row.of = Some(approval.into());
    row.text = text;
    tell(conn, actor, &row)?;
    Ok(())
}

/// A message an agent sent: to the owner, it is told; to another agent, that
/// it waits for the owner's OK is.
pub(super) fn log_message(conn: &Connection, actor: &Actor, m: &MessageRow) -> Result<()> {
    let Some(agent) = m.sender.strip_prefix("agent:") else {
        return Ok(());
    };
    let to_owner = m.recipient == super::OWNER_WRITER;
    let (id, moment, about, text) = match m.status.as_str() {
        "held" => {
            let to = if to_owner { "you" } else { &m.recipient_name };
            let about = format!("A message to {to}");
            (
                format!("al_{}", m.id),
                "needs_you",
                about,
                "It needs your OK before it is sent.".to_string(),
            )
        }
        "sent" if to_owner => (
            format!("al_{}_sent", m.id),
            LOG_NOTE,
            String::new(),
            cut(&m.body, LOG_TEXT_CHARS),
        ),
        _ => return Ok(()),
    };
    // a message doesn't say its run was born of the vault; when it names no
    // one run, any going now counts
    let sensitive = conn
        .prepare(
            "SELECT 1 FROM agent_tasks WHERE sensitive != 0
                 AND CASE WHEN ?1 IS NULL THEN agent_id = ?2 AND status = 'running'
                          ELSE id = ?1 END LIMIT 1",
        )?
        .exists(rusqlite::params![m.task_id, agent])?;
    let todo = match &m.task_id {
        Some(task) => todo_in(conn, task)?,
        None => None,
    };
    let now = now_utc();
    tell(
        conn,
        actor,
        &AgentLogRow {
            id,
            at: now.clone(),
            agent: agent.into(),
            agent_name: name_in(conn, agent)?,
            task: m.task_id.clone(),
            todo,
            moment: moment.into(),
            about: cut(&one_line(&about), ABOUT_CHARS),
            text,
            labels: or_unlabeled(Some(m.carried_labels())),
            sensitive,
            delivery: kept_here(),
            thread: m.thread.clone(),
            of: Some(m.id.clone()),
            updated_at: now,
        },
    )?;
    Ok(())
}

/// What an agent tells the owner itself.
#[derive(Debug, Clone, Default)]
pub struct NewTell {
    /// The agent's id and name: the server's, never the call's.
    pub agent: String,
    pub agent_name: String,
    pub text: String,
    pub labels: Vec<ContentLabel>,
    pub sensitive: bool,
    /// Its runs going now.
    pub runs: Vec<String>,
    /// The to-do it names, one of its own.
    pub todo: Option<String>,
}

/// A connected app's word on a to-do the owner gave it: Hearthloom doesn't
/// run it, so its reports are the only change there is.
#[derive(Debug, Clone, Default)]
pub struct AppReport {
    pub agent: String,
    pub agent_name: String,
    pub todo: String,
    /// Which giving of the to-do (`handoff.turn`): one given again is told
    /// again.
    pub turn: String,
    pub moment: String,
    pub about: String,
    pub text: String,
    pub labels: Vec<ContentLabel>,
}

/// Which lines to read.
#[derive(Debug, Clone, Default)]
pub struct LogFilter {
    pub agent: Option<String>,
    pub moment: Option<String>,
    /// Those of a run or a to-do.
    pub about: Option<String>,
}

impl Store {
    /// Keep what an agent tells the owner, or say which cap it met.
    pub fn agent_log_tell(&self, actor: &Actor, new: &NewTell) -> Result<AgentLogRow> {
        let text = new.text.trim();
        if text.is_empty() {
            bail!("say what to tell the owner");
        }
        if text.chars().count() > TELL_CHARS {
            bail!(
                "keep it under {TELL_CHARS} characters: the whole of it goes in your final answer"
            );
        }
        let now = chrono::Utc::now();
        let stamp =
            |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let (day_ago, now) = (stamp(now - chrono::Duration::hours(24)), stamp(now));
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        // those it added itself: a message it sent has a `ref`
        let told = |since: &str| -> Result<i64> {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM agent_log
                 WHERE agent = ?1 AND moment = 'note' AND ref IS NULL AND at >= ?2",
                [new.agent.as_str(), since],
                |r| r.get(0),
            )?)
        };
        if told(&day_ago)? >= TELLS_A_DAY as i64 {
            bail!("you told the owner {TELLS_A_DAY} things in the last 24 hours, the most an agent may");
        }
        let mut since: Option<String> = None;
        for run in &new.runs {
            let began: Option<String> = conn
                .query_row(
                    "SELECT started_at FROM agent_tasks WHERE id = ?1",
                    [run],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            since = [since, began].into_iter().flatten().min();
        }
        if let Some(since) = since {
            if told(&since)? >= TELLS_A_RUN as i64 {
                bail!(
                    "you told the owner {TELLS_A_RUN} things in this run, the most an agent may: \
                     put the rest in your final answer"
                );
            }
        }
        // the one run it was told in, when that can be told
        let task = match new.runs.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        let todo = match (&new.todo, &task) {
            (Some(todo), _) => Some(todo.clone()),
            (None, Some(task)) => todo_in(&conn, task)?,
            _ => None,
        };
        let about: Option<String> = match &task {
            Some(task) => conn
                .query_row(
                    "SELECT request FROM agent_tasks WHERE id = ?1",
                    [task],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        };
        let id = format!("al_{}", uuid::Uuid::new_v4().simple());
        let row = AgentLogRow {
            thread: task.clone().or(todo.clone()).unwrap_or(id.clone()),
            id,
            at: now.clone(),
            agent: new.agent.clone(),
            agent_name: cut(&one_line(&new.agent_name), NAME_CHARS),
            task,
            todo,
            moment: LOG_NOTE.into(),
            about: cut(&one_line(&about.unwrap_or_default()), ABOUT_CHARS),
            text: text.into(),
            labels: or_unlabeled(Some(new.labels.clone())),
            sensitive: new.sensitive,
            delivery: kept_here(),
            of: None,
            updated_at: now,
        };
        if !tell(&conn, actor, &row)? {
            bail!("only an agent tells the owner things here");
        }
        conn.commit()?;
        Ok(row)
    }

    /// Tell what a connected app reported, once per to-do given and moment.
    pub fn agent_log_app_report(&self, actor: &Actor, new: &AppReport) -> Result<bool> {
        if !COMMS_MOMENTS.contains(&new.moment.as_str()) {
            bail!("an app doesn't report {:?}", new.moment);
        }
        let given: String = new
            .turn
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let part = if new.moment == "started" {
            "started"
        } else {
            "end"
        };
        let now = now_utc();
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let told = tell(
            &conn,
            actor,
            &AgentLogRow {
                id: format!("al_{}_{given}_{part}", new.todo),
                at: now.clone(),
                agent: new.agent.clone(),
                agent_name: cut(&one_line(&new.agent_name), NAME_CHARS),
                task: None,
                todo: Some(new.todo.clone()),
                moment: new.moment.clone(),
                about: cut(&one_line(&new.about), ABOUT_CHARS),
                text: report_words(&new.text, comms_in(&conn, &new.agent)?.chars()),
                labels: or_unlabeled(Some(new.labels.clone())),
                sensitive: false,
                delivery: kept_here(),
                thread: new.todo.clone(),
                of: None,
                updated_at: now,
            },
        )?;
        conn.commit()?;
        Ok(told)
    }

    /// Has what a line is about moved into the vault since: its to-do, or its
    /// run's report? A report FILED there when the run ended doesn't count:
    /// that keeps it from agents and says nothing of what it holds
    /// (`report_place`), so the owner reads its line as they do its job.
    pub fn agent_log_put_away(&self, row: &AgentLogRow) -> Result<bool> {
        let conn = self.lock();
        let todo = conn
            .prepare("SELECT 1 FROM tasks WHERE id = ?1 AND scope = 'private'")?
            .exists([&row.todo])?;
        let report = conn
            .prepare(
                "SELECT 1 FROM episodes WHERE source = 'agent' AND source_ref = 'task:' || ?1
                   AND superseded_by IS NULL AND scope = 'private'
                   AND scope_changed_at IS NOT NULL",
            )?
            .exists([&row.task])?;
        Ok(todo || report)
    }

    pub fn agent_log_entry(&self, id: &str) -> Result<Option<AgentLogRow>> {
        entry_in(&self.lock(), id)
    }

    /// The lines, newest first; none of a run born of the vault unless
    /// `sensitive`. The caller leaves out what else its viewer may not see,
    /// by the labels.
    pub fn agent_log(
        &self,
        which: &LogFilter,
        sensitive: bool,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AgentLogRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_log
             WHERE (?1 IS NULL OR agent = ?1) AND (?2 IS NULL OR moment = ?2)
               AND (?3 IS NULL OR task = ?3 OR todo = ?3)
               AND (?4 OR (sensitive = 0 AND NOT EXISTS (SELECT 1 FROM agent_tasks t
                     WHERE t.id = agent_log.task AND t.sensitive != 0)))
             -- within one second: how a run ended, what came in it, its start
             ORDER BY at DESC,
               CASE moment WHEN 'finished' THEN 0 WHEN 'didnt_finish' THEN 0
                 WHEN 'started' THEN 2 ELSE 1 END, id DESC
             LIMIT ?5 OFFSET ?6"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![
                which.agent,
                which.moment,
                which.about,
                sensitive,
                limit as i64,
                offset as i64
            ],
            row_to_log,
        )?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// The leg's page (`messages_since`'s rule: every row of the last stamp).
    pub fn agent_log_since(&self, since: &str, limit: usize) -> Result<Value> {
        let conn = self.lock();
        let next = super::page_cursor(
            &conn,
            "synced_at",
            "FROM agent_log WHERE synced_at > ?1",
            since,
            limit,
        )?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_log WHERE synced_at > ?1 AND synced_at <= ?2
             ORDER BY synced_at, id"
        ))?;
        let items: Vec<AgentLogRow> = stmt
            .query_map([since, &next], row_to_log)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(json!({"items": items, "next": next}))
    }

    /// Take a peer's page (one of the owner's own nodes): last writer wins
    /// by `updated_at`, an equal stamp by the greater form, and nothing past
    /// `LOG_KEEP_DAYS`. Counts only what it changed.
    pub fn agent_log_apply(&self, batch: &Value) -> Result<usize> {
        let oldest = log_cutoff();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut applied = 0;
        for item in batch["items"].as_array().into_iter().flatten() {
            // one whose labels this build can't read is kept, for no one
            // but the owner with the vault open
            let mut item = item.clone();
            if serde_json::from_value::<Vec<ContentLabel>>(item["labels"].clone()).is_err() {
                item["labels"] = json!([]);
            }
            let Ok(mut row) = serde_json::from_value::<AgentLogRow>(item) else {
                continue;
            };
            if !row.id.starts_with("al_")
                || row.id.len() > 160
                || !agent_id_shaped(&row.agent)
                || !LOG_MOMENTS.contains(&row.moment.as_str())
                || !takes_stamp(&row.at)
                || !takes_stamp(&row.updated_at)
                || row.at < oldest
            {
                continue;
            }
            row.agent_name = cut(&one_line(&row.agent_name), NAME_CHARS);
            row.about = cut(&one_line(&row.about), ABOUT_CHARS + 1);
            row.text = cut(&row.text, LOG_TEXT_CHARS + 1);
            row.labels = or_unlabeled(Some(row.labels));
            if let Some(mine) = entry_in(&tx, &row.id)? {
                let form = |r: &AgentLogRow| json!(r).to_string();
                if (&mine.updated_at, form(&mine)) >= (&row.updated_at, form(&row)) {
                    continue;
                }
            }
            put(&tx, "REPLACE", &row)?;
            applied += 1;
        }
        tx.commit()?;
        Ok(applied)
    }

    /// Delete the lines from before `before`. No tombstone: no node takes one
    /// that old again.
    pub fn agent_log_trim(&self, actor: &Actor, before: &str) -> Result<usize> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let gone = conn.execute("DELETE FROM agent_log WHERE at < ?1", [before])?;
        if gone > 0 {
            record_mutation(
                &conn,
                actor,
                "agent_log_trimmed",
                &format!("agent_log_trimmed:{}", uuid::Uuid::new_v4().simple()),
                &json!({"before": before, "trimmed": gone}),
            )?;
        }
        conn.commit()?;
        Ok(gone)
    }

    /* ————— how it communicates ————— */

    pub fn agent_comms(&self, agent_id: &str) -> Result<Comms> {
        comms_in(&self.lock(), agent_id)
    }

    /// As stored, with its stamp (what a moved agent's bundle carries).
    pub fn agent_comms_stored(&self, agent_id: &str) -> Result<Option<(String, String)>> {
        let row: Option<(Option<String>, Option<String>)> = self
            .lock()
            .query_row(
                "SELECT comms, comms_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(raw, at)| Some((raw?, at.unwrap_or_default()))))
    }

    /// The owner's change, over what is held, in one store operation.
    pub fn agent_comms_set(&self, actor: &Actor, agent_id: &str, changes: &Value) -> Result<Comms> {
        let known = agent_id_shaped(agent_id)
            && (self.agent(agent_id)?.is_some()
                || self
                    .agent_directory()?
                    .iter()
                    .any(|(a, _, _)| a.id == agent_id));
        if !known {
            bail!("no such agent");
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        governance_row_for(&tx, agent_id)?;
        let next = comms_in(&tx, agent_id)?.merged(changes)?;
        let held_at: Option<String> = tx.query_row(
            "SELECT comms_at FROM governance WHERE id = ?1",
            [agent_id],
            |r| r.get(0),
        )?;
        let at =
            super::repair::stamp_after(&held_at.filter(|p| valid_stamp(p)).unwrap_or_default());
        tx.execute(
            "UPDATE governance SET comms = ?2, comms_at = ?3 WHERE id = ?1",
            rusqlite::params![agent_id, serde_json::to_string(&next)?, at],
        )?;
        super::journal_row(&tx, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &tx,
            actor,
            "comms_set",
            &format!("comms_set:{agent_id}:{at}"),
            &json!({"id": agent_id, "comms": next}),
        )?;
        tx.commit()?;
        Ok(next)
    }

    /// Take one as stored on another node, by the agents leg's rule.
    pub fn agent_comms_adopt(
        &self,
        actor: &Actor,
        agent_id: &str,
        raw: &str,
        at: &str,
    ) -> Result<bool> {
        if !agent_id_shaped(agent_id) {
            bail!("how it communicates belongs to one agent");
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        governance_row_for(&tx, agent_id)?;
        if comms_lww(&tx, agent_id, raw, at)? == 0 {
            return Ok(false);
        }
        super::journal_row(&tx, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &tx,
            actor,
            "comms_adopted",
            &format!("comms_adopted:{agent_id}:{at}"),
            &json!({"id": agent_id, "comms": Comms::from_stored(raw)}),
        )?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{AgentIn, AgentRow, NewMessage};

    fn owner() -> Actor {
        Actor::new("human:dashboard")
    }

    fn hand(s: &Store, name: &str) -> AgentRow {
        let config = json!({"command": "claude", "cwd": "/tmp"});
        let new = AgentIn {
            name: name.into(),
            harness: "claude_code".into(),
            config,
            enabled: Some(true),
        };
        s.save_agent(&owner(), None, &new).unwrap()
    }

    fn queued(s: &Store, agent: &AgentRow, what: &str, sensitive: bool) -> String {
        let id = s
            .create_agent_task(
                &owner(),
                None,
                Some(&agent.id),
                what,
                what,
                &[],
                None,
                sensitive,
            )
            .unwrap()
            .id;
        moves(s, &id, "queued", None, None);
        id
    }

    fn moves(s: &Store, id: &str, to: &str, result: Option<&str>, error: Option<&str>) {
        s.set_agent_task_status(&owner(), id, to, result, error, None)
            .unwrap();
    }

    fn starts(s: &Store, id: &str) {
        s.start_agent_task(&owner(), id, "nd_1", "here", true, "claude_code")
            .unwrap();
    }

    fn log(s: &Store) -> Vec<AgentLogRow> {
        let mut rows = s.agent_log(&LogFilter::default(), true, 100, 0).unwrap();
        rows.reverse();
        rows
    }

    fn told(s: &Store) -> Vec<(String, String, String)> {
        let mut rows: Vec<_> = log(s)
            .into_iter()
            .map(|r| (r.moment, r.about, r.text))
            .collect();
        rows.sort();
        rows
    }

    fn line(moment: &str, about: &str, text: &str) -> (String, String, String) {
        (moment.into(), about.into(), text.into())
    }

    fn note(agent: &AgentRow, text: &str, runs: &[&str]) -> NewTell {
        NewTell {
            agent: agent.id.clone(),
            agent_name: agent.name.clone(),
            text: text.into(),
            labels: vec![ContentLabel::outside("a test", true)],
            runs: runs.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    /// A v87 file gets the table, its leg's stamp and the two columns, and
    /// opening it twice changes nothing.
    #[test]
    fn test_the_migration_is_additive_and_runs_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("db");
        let s = Store::open(&path).unwrap();
        let agent = hand(&s, "Scout");
        for back in [
            "DROP TABLE agent_log; ALTER TABLE governance DROP COLUMN comms;
             ALTER TABLE governance DROP COLUMN comms_at; PRAGMA user_version = 87;",
            "PRAGMA user_version = 87;",
        ] {
            s.lock().execute_batch(back).unwrap();
            let s = Store::open(&path).unwrap();
            assert_eq!(s.agent_comms(&agent.id).unwrap(), Comms::default());
            s.agent_log_tell(&owner(), &note(&agent, "hello", &[]))
                .unwrap();
            assert!(!s.agent_log_since("", 10).unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty());
        }
    }

    /// EACH CHANGE OF STATUS IS TOLD ONCE, by what the run's status says;
    /// "started" only when asked for.
    #[test]
    fn test_a_run_is_told_once_from_its_status() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let quiet = queued(&s, &agent, "count the boats", false);
        starts(&s, &quiet);
        assert!(log(&s).is_empty(), "started is off");
        moves(&s, &quiet, "done", Some("**DONE.** Twelve boats."), None);
        moves(&s, &quiet, "done", None, None);
        assert_eq!(
            told(&s),
            [line("finished", "count the boats", "Twelve boats.")]
        );

        s.agent_comms_set(&owner(), &agent.id, &json!({"moments": COMMS_MOMENTS}))
            .unwrap();
        let asks = queued(&s, &agent, "ask", false);
        starts(&s, &asks);
        // put back and started again (a restart): the same line
        moves(&s, &asks, "queued", None, None);
        starts(&s, &asks);
        moves(&s, &asks, "done", Some("NOT DONE: the gate is shut"), None);
        let breaks = queued(&s, &agent, "break", false);
        starts(&s, &breaks);
        moves(&s, &breaks, "failed", Some("half"), Some("it crashed"));
        let never = queued(&s, &agent, "never began", false);
        moves(&s, &never, "cancelled", None, Some("cancelled by you"));
        let no = queued(&s, &agent, "not allowed", false);
        moves(&s, &no, "refused", None, Some("your policy says no"));
        assert_eq!(
            told(&s),
            [
                line("didnt_finish", "ask", "The gate is shut"),
                line("didnt_finish", "break", "it crashed"),
                line("didnt_finish", "not allowed", "your policy says no"),
                line("finished", "count the boats", "Twelve boats."),
                line("started", "ask", ""),
                line("started", "break", ""),
            ]
        );
        let first = &log(&s)[0];
        assert_eq!(
            first.delivery,
            json!([{"channel": "hearthloom", "state": "kept"}])
        );
        assert_eq!(first.thread, *first.task.as_ref().unwrap());
        assert!(first
            .labels
            .iter()
            .any(|l| l.kind == super::super::AGENT_WORDS));
    }

    /// Stopping an agent ends its runs in one statement each: the running
    /// one is told, the one that hadn't begun isn't.
    #[test]
    fn test_a_stop_is_told_for_the_run_it_ended() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let going = queued(&s, &agent, "going", false);
        starts(&s, &going);
        queued(&s, &agent, "waiting", false);
        s.agent_stop_set(&owner(), &agent.id, true, "enough")
            .unwrap();
        let told = told(&s);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (told[0].0.as_str(), told[0].1.as_str()),
            ("didnt_finish", "going")
        );
    }

    #[test]
    fn test_what_waits_for_an_ok_is_told_once() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let id = queued(&s, &agent, "tidy", false);
        for (summary, detail, status) in [
            ("delete\nold drafts", json!({}), "pending"),
            (
                "Bash: {…}",
                json!({"input": {"command": "rm\n-r old"}}),
                "pending",
            ),
            ("read a page", json!({}), "auto"),
        ] {
            s.add_approval(&id, "tool", None, summary, &detail, status, None)
                .unwrap();
        }
        let mut waits = told(&s);
        waits.sort();
        assert_eq!(
            waits,
            [
                line("needs_you", "tidy", "It asks to run: rm -r old"),
                line("needs_you", "tidy", "It asks to: delete old drafts"),
            ]
        );
        assert!(log(&s)[0].of.as_ref().unwrap().starts_with("ap_"));
    }

    /// The level of detail says how much of a report a line keeps.
    #[test]
    fn test_the_detail_cuts_the_report() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let long = "word ".repeat(2000);
        for (detail, most) in COMMS_DETAIL {
            s.agent_comms_set(&owner(), &agent.id, &json!({ "detail": detail }))
                .unwrap();
            let id = queued(&s, &agent, detail, false);
            starts(&s, &id);
            moves(&s, &id, "done", Some(&long), None);
            let row = s.agent_log_entry(&format!("al_{id}_end")).unwrap().unwrap();
            assert!(row.text.ends_with('…'));
            let kept = row.text.chars().count();
            assert!(kept <= most + 1 && kept + 10 > *most, "{detail}: {kept}");
        }
    }

    /// A run born of the vault is read only when the caller says it may be,
    /// before the limit, and so is what its agent said meanwhile.
    #[test]
    fn test_a_vault_born_line_is_left_out_before_the_limit() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let open = queued(&s, &agent, "open", false);
        starts(&s, &open);
        moves(&s, &open, "done", Some("fine"), None);
        let shut = queued(&s, &agent, "shut", true);
        starts(&s, &shut);
        s.message_record(
            &owner(),
            &NewMessage {
                sender: format!("agent:{}", agent.id),
                sender_name: "Scout".into(),
                recipient: "owner".into(),
                recipient_name: "the owner".into(),
                body: "a secret".into(),
                status: "sent".into(),
                ..Default::default()
            },
        )
        .unwrap();
        // one that didn't say so itself
        s.agent_log_tell(&owner(), &note(&agent, "another secret", &[&shut]))
            .unwrap();
        moves(&s, &shut, "done", Some("hidden"), None);
        assert_eq!(log(&s).len(), 4);
        let shown = s.agent_log(&LogFilter::default(), false, 1, 0).unwrap();
        assert_eq!(shown[0].about, "open");
        assert_eq!(
            s.agent_log(&LogFilter::default(), false, 9, 0)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_an_agents_own_notes_are_capped() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let refused = |new: &NewTell| s.agent_log_tell(&owner(), new).unwrap_err().to_string();
        assert!(refused(&note(&agent, " ", &[])).contains("say what"));
        assert!(refused(&note(&agent, &"x".repeat(TELL_CHARS + 1), &[])).contains("under"));
        // every moment off: a note is kept all the same
        s.agent_comms_set(&owner(), &agent.id, &json!({"moments": []}))
            .unwrap();
        let run = queued(&s, &agent, "look", false);
        starts(&s, &run);
        for _ in 0..TELLS_A_RUN {
            let row = s
                .agent_log_tell(&owner(), &note(&agent, "hm", &[&run]))
                .unwrap();
            assert_eq!(
                (row.task.as_ref(), row.about.as_str()),
                (Some(&run), "look")
            );
        }
        assert!(refused(&note(&agent, "hm", &[&run])).contains("in this run"));
        for _ in TELLS_A_RUN..TELLS_A_DAY {
            s.agent_log_tell(&owner(), &note(&agent, "hm", &[]))
                .unwrap();
        }
        assert!(refused(&note(&agent, "hm", &[])).contains("24 hours"));
        assert_eq!(log(&s).len(), TELLS_A_DAY);
    }

    /// TWO NODES: a line crosses as it is, a page taken twice changes
    /// nothing, a run that ended differently on each has one end on both,
    /// and nothing past its time is taken.
    #[test]
    fn test_lines_sync_once_and_settle_alike() {
        let (a, b) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let agent = hand(&a, "Scout");
        let id = queued(&a, &agent, "count", false);
        starts(&a, &id);
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        moves(&a, &id, "done", Some("DONE. Twelve."), None);
        moves(&b, &id, "cancelled", None, Some("cancelled by you"));
        // the later of the two, by the task's own stamp
        b.lock()
            .execute(
                "UPDATE agent_log SET updated_at = '2020-01-01T00:00:00Z' WHERE task = ?1",
                [&id],
            )
            .unwrap();
        let page = a.agent_log_since("", 100).unwrap();
        assert_eq!(b.agent_log_apply(&page).unwrap(), 1);
        assert_eq!(b.agent_log_apply(&page).unwrap(), 0);
        a.agent_log_apply(&b.agent_log_since("", 100).unwrap())
            .unwrap();
        assert_eq!(told(&b), [line("finished", "count", "Twelve.")]);
        assert_eq!(log(&a), log(&b));

        let mut old = page.clone();
        old["items"][0]["id"] = json!("al_old");
        old["items"][0]["at"] = json!("2020-01-01T00:00:00Z");
        let mut odd = page.clone();
        odd["items"][0]["id"] = json!("al_odd");
        odd["items"][0]["labels"] = json!("?");
        let mut wrong = page;
        wrong["items"][0]["moment"] = json!("paid");
        assert_eq!(b.agent_log_apply(&old).unwrap(), 0);
        assert_eq!(b.agent_log_apply(&wrong).unwrap(), 0);
        assert_eq!(b.agent_log_apply(&odd).unwrap(), 1);
        let kept = b.agent_log_entry("al_odd").unwrap().unwrap();
        assert!(
            kept.labels[0].outside && !kept.labels[0].locked,
            "fails closed"
        );
    }

    #[test]
    fn test_old_lines_go() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        s.agent_log_tell(&owner(), &note(&agent, "hm", &[]))
            .unwrap();
        assert_eq!(s.agent_log_trim(&owner(), &log_cutoff()).unwrap(), 0);
        assert_eq!(
            s.agent_log_trim(&owner(), "2999-01-01T00:00:00Z").unwrap(),
            1
        );
        assert!(log(&s).is_empty());
    }

    /// HOW IT COMMUNICATES: strict in, forgiving out, and by its own stamp
    /// on the agents leg, where an older node's row changes nothing.
    #[test]
    fn test_comms_are_checked_and_sync_by_their_own_stamp() {
        let (a, b) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let agent = hand(&a, "Scout");
        for wrong in [
            json!({"detail": "chatty"}),
            json!({"moments": ["note"]}),
            json!({"send_to": "someone"}),
            json!({"note": "x".repeat(COMMS_NOTE_CHARS + 1)}),
            json!("short"),
        ] {
            assert!(a.agent_comms_set(&owner(), &agent.id, &wrong).is_err());
        }
        let set = a
            .agent_comms_set(
                &owner(),
                &agent.id,
                &json!({"detail": "short", "moments": ["finished", "started"]}),
            )
            .unwrap();
        assert_eq!(set.moments, ["started", "finished"]);
        let set = a
            .agent_comms_set(&owner(), &agent.id, &json!({"note": "name the boats"}))
            .unwrap();
        assert_eq!((set.detail.as_str(), set.moments.len()), ("short", 2));
        let mut page = a.agents_sync_export("").unwrap();
        b.agents_sync_apply(&page).unwrap();
        assert_eq!(b.agent_comms(&agent.id).unwrap(), set);
        for row in page["governance"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("comms");
            row["updated_at"] = json!(now_utc());
        }
        b.agents_sync_apply(&page).unwrap();
        assert_eq!(b.agent_comms(&agent.id).unwrap(), set);
        let (raw, at) = a.agent_comms_stored(&agent.id).unwrap().unwrap();
        assert!(!b.agent_comms_adopt(&owner(), &agent.id, &raw, &at).unwrap());
        let odd = Comms::from_stored(r#"{"detail":"loud","moments":["paid","finished"]}"#);
        assert_eq!(
            (odd.detail.as_str(), odd.moments),
            ("normal", vec!["finished".to_string()])
        );
        assert_eq!(Comms::from_stored("?"), Comms::default());
    }
}
