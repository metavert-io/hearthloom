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
//! `delivery` is always `KEPT_HERE`: nothing here sends anything. What a
//! messaging channel did with a line is in `channel_outbox`
//! (`store/channels.rs`), and the daemon's view adds it to the line's.
//!
//! A LINE IS A COPY: may its words still be read is decided from what they
//! were copied from as it is NOW, by `Store::agent_log_standing` alone.
//!
//! BOUNDED: `LOG_KEEP_DAYS`, by the same rule on every node (a line past it
//! is not taken from a peer either), `LOG_TEXT_CHARS`, and the caps on what
//! an agent adds, checked in the transaction that adds it.

use std::collections::{BTreeSet, HashMap};

use anyhow::{anyhow, bail, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::agents::{row_to_task, TASK_COLS};
use super::charters::{takes_stamp, valid_stamp};
use super::clearance::{agent_id_shaped, governance_row_for, run_words, LOG_WORDS};
use super::coordination::MessageRow;
use super::privacy::{load_rules, rules_match_text, PrivacyRule};
use super::{
    record_mutation, Actor, AgentTaskRow, ContentLabel, Store, PRESET_FETCH, PRESET_PROCEDURE,
};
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

/// Why a run failed that never came back (`agent_tasks.error`).
pub const NO_RESULT_WHY: &str = "no result arrived in time";
/// `agent_tasks.report_kept`: its report is in the vault only so that no
/// agent reads it (daemon `report_place`), not for what it holds.
pub const REPORT_KEPT_FROM_AGENTS: &str = "from_agents";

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
/// moment says, and what set that word apart. The rest is kept to the
/// letter: it can begin with a path, an option or a name.
fn report_words(text: &str, most: usize) -> String {
    cut(report_body(text), most)
}

/// A report without the word it begins with.
pub fn report_body(text: &str) -> &str {
    marker(text)
        .and_then(|(_, rest)| {
            let dressed = text.trim_start();
            let dress = dressed.len() - dressed.trim_start_matches(['*', '_', '(', '[']).len();
            after_marker(rest, dress)
        })
        .unwrap_or(text)
}

/// What a run that ended said, or why it didn't: the one of its two texts
/// that says how it ended.
pub fn ended_words(task: &AgentTaskRow) -> Option<&str> {
    let filled = |t: &'_ Option<String>| t.as_ref().is_some_and(|t| !t.trim().is_empty());
    let (first, second) = if task.status == "done" {
        (&task.result, &task.error)
    } else {
        (&task.error, &task.result)
    };
    [first, second]
        .into_iter()
        .find(|t| filled(t))
        .and_then(|t| t.as_deref())
}

/// What follows a marker, without its punctuation and as many closing `*`,
/// `_`, `)` and `]` as opened before it (`dress`). None: the word goes
/// straight on (`DONE.txt`), so nothing sets it apart.
fn after_marker(rest: &str, dress: usize) -> Option<&str> {
    let closes = |s: &str| s.len() - s.trim_start_matches(['*', '_', ')', ']']).len();
    let ends = |s: &str| s.chars().next().is_none_or(char::is_whitespace);
    let mut at = &rest[closes(rest).min(dress)..];
    let left = dress - closes(rest).min(dress);
    // `.`, `:`, `!` … up to a space, or a colon with the words right after
    let after = at.trim_start_matches(['.', ':', ',', ';', '!']);
    let after = &after[closes(after).min(left)..];
    if !ends(after) {
        return at.strip_prefix([':', '—', '–']).map(str::trim_start);
    }
    at = after;
    let words = at.trim_start();
    // a dash or a colon on its own, on the marker's line (on the next it is
    // a list's)
    let same_line = !at[..at.len() - words.len()].contains('\n');
    Some(match words.strip_prefix(['-', '—', '–', ':']) {
        Some(more) if same_line && ends(more) => more.trim_start(),
        _ => words,
    })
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

pub(super) fn name_in(conn: &Connection, agent: &str) -> Result<String> {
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

/// EVERY RUN A TO-DO OF THE OWNER'S WAS GIVEN FOR, as its hand-over names them:
/// `todo`, `run`, and whether it is the `last` one (`job`) or one of those
/// before (`earlier`). THE ONE READING of it: what puts the to-do away puts all
/// of them away.
pub(super) const TODO_RUNS: &str = "
    SELECT t.id AS todo, r.value AS run, r.path = '$' AS last
    FROM tasks t, json_tree(CASE WHEN json_valid(t.handoff) THEN t.handoff ELSE '{}' END) r
    WHERE t.handoff IS NOT NULL AND r.type = 'text'
      AND (r.fullkey = '$.job' OR r.path = '$.earlier')";

/// The to-do a run is for: the owner's, or one an agent made.
fn todo_in(conn: &Connection, task: &str) -> Result<Option<String>> {
    conn.query_row(
        &format!(
            "SELECT id FROM agent_todos WHERE job = ?1
             UNION ALL
             SELECT todo FROM ({TODO_RUNS}) WHERE run = ?1
             LIMIT 1"
        ),
        [task],
        |r| r.get(0),
    )
    .optional()
    .map_err(Into::into)
}

/// What a run's report carries: its agent's words, under the clearance the
/// run started under, and everything the run was given, read or brought back.
fn labels_of(conn: &Connection, task: &AgentTaskRow) -> Result<Vec<ContentLabel>> {
    let mut labels = vec![run_words(conn, &task.id)?];
    carry(&mut labels, task);
    Ok(labels)
}

/// Add what a run was given, read or brought back.
fn carry(labels: &mut Vec<ContentLabel>, task: &AgentTaskRow) {
    for label in [&task.taint_labels, &task.brief_labels, &task.output_labels]
        .into_iter()
        .flatten()
    {
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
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
        labels: labels_of(conn, task)?,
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
        let words = ended_words(&task).unwrap_or("");
        row.text = report_words(words, comms_in(conn, &agent)?.chars());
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
    // decided when it was recorded (`decide_sensitive`), not by what runs now
    let sensitive: Option<bool> = conn.query_row(
        "SELECT sensitive FROM agent_messages WHERE id = ?1",
        [&m.id],
        |r| r.get(0),
    )?;
    let sensitive = sensitive.unwrap_or(true);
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

/// The page's statement and its arguments, but the limit and the offset. Only
/// what was asked for is in it: a test for "any" would keep SQLite off the
/// agent's index.
fn log_sql(which: &LogFilter, sensitive: bool) -> (String, Vec<SqlValue>) {
    // on `at`, so that it reads the index in order and stops at the limit
    let mut wheres = vec!["at > ''".to_string()];
    let mut args: Vec<SqlValue> = Vec::new();
    for (test, value) in [
        ("agent = ?", &which.agent),
        ("moment = ?", &which.moment),
        ("(task = ? OR todo = ?)", &which.about),
    ] {
        if let Some(value) = value {
            args.push(value.clone().into());
            wheres.push(test.replace('?', &format!("?{}", args.len())));
        }
    }
    if !sensitive {
        wheres.push(
            "sensitive = 0 AND NOT EXISTS (SELECT 1 FROM agent_tasks t
                 WHERE t.id = agent_log.task AND t.sensitive != 0)"
                .into(),
        );
    }
    let sql = format!(
        "SELECT {COLS} FROM agent_log WHERE {}
         -- within one second: how a run ended, what came in it, its start
         ORDER BY at DESC,
           CASE moment WHEN 'finished' THEN 0 WHEN 'didnt_finish' THEN 0
             WHEN 'started' THEN 2 ELSE 1 END, id DESC
         LIMIT ?{} OFFSET ?{}",
        wheres.join(" AND "),
        args.len() + 1,
        args.len() + 2
    );
    (sql, args)
}

/* ————— may its words be read now ————— */

/// Whether a line's words may be read now, and what they carry
/// (`Store::agent_log_standing`).
#[derive(Debug, Clone, Default)]
pub struct LogStanding {
    /// By the owner with the vault shut. (With it open: always.)
    pub owner: bool,
    /// By anyone else, whose own clearance is asked besides: an agent, a
    /// connection, a restricted Ask, a brief.
    pub others: bool,
    /// Its run hasn't ended, or its report is here. Until then nobody can say
    /// where the line belongs (the report can turn out to be the vault's), so
    /// neither of the two above may read it.
    pub settled: bool,
    /// What they carry: the line's labels and its run's, as the record has
    /// them now.
    pub labels: Vec<ContentLabel>,
    /// The run's report, as it stands. Apart, since the owner may read a line
    /// whose report is only kept from agents.
    pub report: Vec<ContentLabel>,
}

struct Facts {
    owner: bool,
    others: bool,
    settled: bool,
    labels: Vec<ContentLabel>,
    /// The episodes of its run's report that stand.
    reports: Vec<String>,
}

/// The runs whose to-do is in the vault now.
pub(super) fn runs_put_away(conn: &Connection) -> Result<BTreeSet<String>> {
    conn.prepare(&format!(
        "SELECT job FROM agent_todos WHERE job IS NOT NULL AND sensitive != 0
         UNION
         SELECT run FROM ({TODO_RUNS}) JOIN tasks ON id = todo WHERE scope = 'private'"
    ))?
    .query_map([], |r| r.get(0))?
    .collect::<std::result::Result<_, _>>()
    .map_err(Into::into)
}

/// What each line rests on, but for what its labels name.
fn facts_of(conn: &Connection, rows: &[AgentLogRow]) -> Result<Vec<Facts>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let rules = load_rules(conn)?;
    // the runs of to-dos that are put away (a to-do can name its run after a
    // line about it was written)
    let away = runs_put_away(conn)?;
    rows.iter()
        .map(|row| {
            let mut f = Facts {
                owner: true,
                others: true,
                settled: true,
                labels: row.labels.clone(),
                reports: Vec::new(),
            };
            let mut hidden =
                row.sensitive || rules_match_text(&rules, &format!("{}\n{}", row.about, row.text));
            if let Some(todo) = &row.todo {
                hidden |= todo_put_away(conn, todo)?;
            }
            if let Some(task) = &row.task {
                hidden |= away.contains(task);
                hidden |= !run_stands(conn, &rules, row, task, &mut f)?;
            }
            if hidden {
                (f.owner, f.others) = (false, false);
            }
            Ok(f)
        })
        .collect()
}

/// In the vault, or not held here.
fn todo_put_away(conn: &Connection, id: &str) -> Result<bool> {
    let sql = if id.starts_with("ao_") {
        "SELECT sensitive != 0 FROM agent_todos WHERE id = ?1"
    } else {
        "SELECT scope = 'private' FROM tasks WHERE id = ?1"
    };
    let away: Option<Option<bool>> = conn.query_row(sql, [id], |r| r.get(0)).optional()?;
    Ok(away.flatten().unwrap_or(true))
}

/// The run a line is about, and its report: false when neither the owner
/// with the vault shut nor anyone else may read the line. Adds what the run
/// carries.
fn run_stands(
    conn: &Connection,
    rules: &[PrivacyRule],
    row: &AgentLogRow,
    task: &str,
    f: &mut Facts,
) -> Result<bool> {
    let run = conn
        .query_row(
            &format!("SELECT {TASK_COLS}, report_kept FROM agent_tasks WHERE id = ?1"),
            [task],
            |r| Ok((row_to_task(r)?, r.get::<_, Option<String>>("report_kept")?)),
        )
        .optional()?;
    let Some((run, kept)) = run.filter(|(run, _)| !run.sensitive) else {
        return Ok(false);
    };
    carry(&mut f.labels, &run);
    let end = row.id == format!("al_{task}_end");
    let ends = end && !row.text.is_empty();
    if ends && run.preset.as_deref() == Some(PRESET_PROCEDURE) && run.output_labels.is_empty() {
        f.labels.push(ContentLabel::unlabeled(
            "what a procedure brought back (not labelled yet)",
            false,
        ));
    }
    let filed: Vec<(String, bool, bool, bool)> = conn
        .prepare(
            "SELECT id, superseded_by IS NULL, scope = 'private', scope_changed_at IS NOT NULL
             FROM episodes /* all-episodes: labels only, to decide what may be shown */
             WHERE source = 'agent' AND source_ref = 'task:' || ?1",
        )?
        .query_map([task], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    if filed.is_empty() {
        // one comes with a run's own words: until it is here, where they
        // belong isn't known. Why Hearthloom ended a run has none
        let error = run.error.as_deref().unwrap_or("").trim();
        let hearthlooms = match run.status.as_str() {
            "cancelled" | "refused" => !error.is_empty(),
            _ => error == NO_RESULT_WHY,
        };
        // the line can be here before its run says it ended
        let over = end || super::agents::TASK_ENDED.contains(&run.status.as_str());
        f.settled = !over || hearthlooms;
        return Ok(f.settled);
    }
    for (id, _, private, moved) in filed.into_iter().filter(|(_, stands, ..)| *stands) {
        if private {
            f.others = false;
            f.owner &= !moved
                && kept.as_deref() == Some(REPORT_KEPT_FROM_AGENTS)
                && !report_matches(conn, rules, &id)?;
        }
        f.reports.push(id);
    }
    // replaced by nothing that stands: retired, or taken away
    Ok(!f.reports.is_empty())
}

/// Does a privacy rule match a report as it is kept? One that can't be read
/// counts as matched.
fn report_matches(conn: &Connection, rules: &[PrivacyRule], id: &str) -> Result<bool> {
    if rules.is_empty() {
        return Ok(false);
    }
    let text: Option<String> = conn
        .query_row(
            "SELECT title || char(10) || body FROM episode_fts WHERE rowid =
                 (SELECT fts_rowid FROM episodes WHERE id = ?1 /* all-episodes: matched, never shown */)",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text.is_none_or(|text| rules_match_text(rules, &text)))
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

    /// MAY THESE LINES' WORDS BE READ NOW, one answer per line, in one read of
    /// all of them. A line is a copy, and the right to read it lives where it
    /// was copied from: its run (born of the vault, what it carries), its
    /// report (put away, retired, matched by a privacy rule), its to-do, and
    /// each thing its labels name. EVERY reader of the log asks this — the
    /// daemon's `agent_log::shown`, and `labels_read_again` for words taken
    /// from a line (`LOG_WORDS`). What can't be told hides it.
    pub fn agent_log_standing(&self, rows: &[AgentLogRow]) -> Result<Vec<LogStanding>> {
        let mut facts = facts_of(&self.lock(), rows)?;
        // the lines whose words these carry, and those they carry in turn
        let mut held: HashMap<String, Option<usize>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            held.insert(row.id.clone(), Some(i));
        }
        loop {
            let named: BTreeSet<String> = facts
                .iter()
                .flat_map(|f| &f.labels)
                .filter(|l| l.kind == LOG_WORDS)
                .map(|l| l.id.clone().unwrap_or_default())
                .filter(|id| !held.contains_key(id))
                .collect();
            if named.is_empty() {
                break;
            }
            let conn = self.lock();
            let mut more = Vec::new();
            for id in named {
                let row = entry_in(&conn, &id)?;
                held.insert(id, row.as_ref().map(|_| facts.len() + more.len()));
                more.extend(row);
            }
            facts.extend(facts_of(&conn, &more)?);
        }
        // everything they carry, read again at once
        let all: Vec<ContentLabel> = facts.iter().flat_map(|f| f.labels.clone()).collect();
        let mut fresh = self.record_labels_read_again(&all)?.into_iter();
        for f in &mut facts {
            f.labels = fresh.by_ref().take(f.labels.len()).collect();
            f.others &= !f
                .labels
                .iter()
                .any(|l| l.area.as_deref() == Some("private"));
            f.owner &= f.labels.iter().all(ContentLabel::open_while_locked);
        }
        // a line that carries one put away is put away with it
        loop {
            let mut changed = false;
            for i in 0..facts.len() {
                let (mut owner, mut others) = (facts[i].owner, facts[i].others);
                let mut settled = facts[i].settled;
                for l in facts[i].labels.iter().filter(|l| l.kind == LOG_WORDS) {
                    let of = l.id.as_ref().and_then(|id| held.get(id)).copied().flatten();
                    owner &= of.is_some_and(|of| facts[of].owner);
                    others &= of.is_some_and(|of| facts[of].others);
                    settled &= of.is_some_and(|of| facts[of].settled);
                }
                let was = (facts[i].owner, facts[i].others, facts[i].settled);
                changed |= (owner, others, settled) != was;
                (facts[i].owner, facts[i].others, facts[i].settled) = (owner, others, settled);
            }
            if !changed {
                break;
            }
        }
        facts
            .into_iter()
            .take(rows.len())
            .map(|f| {
                Ok(LogStanding {
                    owner: f.owner,
                    others: f.others,
                    settled: f.settled,
                    labels: f.labels,
                    report: self.episode_labels(&f.reports)?,
                })
            })
            .collect()
    }

    /// MAY WHAT THESE RUNS SAID BE READ NOW, one answer per run: the rule of
    /// the log's lines asked of each run's whole text, whether or not its line
    /// was kept. For the runs that have ended.
    pub fn agent_runs_standing(&self, runs: &[AgentTaskRow]) -> Result<Vec<LogStanding>> {
        let lines = {
            let conn = self.lock();
            runs.iter()
                .map(|run| {
                    let id = format!("al_{}_end", run.id);
                    // the line kept of it knows the to-do it was for, also when
                    // that to-do was given again since
                    let mut line = match entry_in(&conn, &id)? {
                        Some(line) => line,
                        None => line_of(
                            &conn,
                            run,
                            run.agent_id.as_deref().unwrap_or(""),
                            id,
                            "finished",
                            run.updated_at.clone(),
                        )?,
                    };
                    line.about = run.request.clone();
                    line.text = [&run.result, &run.error]
                        .into_iter()
                        .flatten()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n");
                    Ok(line)
                })
                .collect::<Result<Vec<_>>>()?
        };
        self.agent_log_standing(&lines)
    }

    /// `labels_read_again` for words taken from the log's lines: `private`
    /// once the line is put away or gone.
    pub(super) fn log_labels_read_again(&self, labels: &mut [ContentLabel]) -> Result<()> {
        let ids: BTreeSet<String> = labels
            .iter()
            .filter(|l| l.kind == LOG_WORDS)
            .filter_map(|l| l.id.clone())
            .collect();
        if ids.is_empty() && !labels.iter().any(|l| l.kind == LOG_WORDS) {
            return Ok(());
        }
        let mut rows = Vec::new();
        for id in &ids {
            rows.extend(self.agent_log_entry(id)?);
        }
        let standing = self.agent_log_standing(&rows)?;
        let open: BTreeSet<&str> = rows
            .iter()
            .zip(&standing)
            .filter(|(_, s)| s.others)
            .map(|(r, _)| r.id.as_str())
            .collect();
        for label in labels.iter_mut().filter(|l| l.kind == LOG_WORDS) {
            let stands = label.id.as_deref().is_some_and(|id| open.contains(id));
            label.area = (!stands).then(|| "private".into());
        }
        Ok(())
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
        let (sql, mut args) = log_sql(which, sensitive);
        args.extend([(limit as i64).into(), (offset as i64).into()]);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), row_to_log)?;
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
    use crate::store::{AgentIn, AgentRow, Clearance, NewMessage};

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
             ALTER TABLE governance DROP COLUMN comms_at;
             ALTER TABLE agent_messages DROP COLUMN sensitive;
             ALTER TABLE agent_tasks DROP COLUMN report_kept; PRAGMA user_version = 87;",
            "PRAGMA user_version = 87;",
        ] {
            s.lock().execute_batch(back).unwrap();
            let s = Store::open(&path).unwrap();
            assert_eq!(s.agent_comms(&agent.id).unwrap(), Comms::default());
            s.set_agent_task_report_kept("at_none").unwrap();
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
                line("didnt_finish", "ask", "the gate is shut"),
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

    /// WHAT A RUN READ UNDER A CLEARANCE IT NO LONGER HOLDS isn't passed off
    /// as read under the one it holds: its report's words name none.
    #[test]
    fn test_a_clearance_changed_during_a_run_is_not_the_one_its_words_name() {
        let s = Store::open_in_memory().unwrap();
        let agent = hand(&s, "Scout");
        let narrow =
            Clearance::check(&json!({"memory": "compartments", "compartments": ["area:work"]}))
                .unwrap();
        let under = |id: &str| {
            let row = s.agent_log_entry(&format!("al_{id}_end")).unwrap().unwrap();
            row.labels[0].written_under.clone()
        };
        s.agent_clearance_set(&owner(), &agent.id, &Clearance::all())
            .unwrap();
        let wide = queued(&s, &agent, "wide", false);
        starts(&s, &wide);
        s.agent_clearance_set(&owner(), &agent.id, &narrow).unwrap();
        moves(&s, &wide, "done", Some("read it all"), None);
        assert_eq!(under(&wide), None);
        let kept = queued(&s, &agent, "kept", false);
        starts(&s, &kept);
        moves(&s, &kept, "done", Some("read work"), None);
        assert_eq!(under(&kept).unwrap().compartments, ["area:work"]);
        // one refused before it began read nothing
        let never = queued(&s, &agent, "never", false);
        moves(&s, &never, "refused", None, Some("your policy says no"));
        assert_eq!(under(&never).unwrap().compartments, ["area:work"]);
    }

    /// A MESSAGE HELD FOR THE OWNER'S OK is of the vault if its run was, also
    /// when it is sent after that run ended, by another node, or by one that
    /// was never told.
    #[test]
    fn test_a_held_message_keeps_what_was_decided_when_it_was_written() {
        let (a, b) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let agent = hand(&a, "Scout");
        let held = |body: &str| {
            let new = NewMessage {
                sender: format!("agent:{}", agent.id),
                sender_name: "Scout".into(),
                recipient: "owner".into(),
                recipient_name: "the owner".into(),
                body: body.into(),
                status: "held".into(),
                ..Default::default()
            };
            a.message_record(&owner(), &new).unwrap().id
        };
        let shut = queued(&a, &agent, "shut", true);
        starts(&a, &shut);
        let (here, there) = (held("a secret"), held("another secret"));
        moves(&a, &shut, "done", Some("hidden"), None);
        let open = held("nothing much");
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        b.messages_apply(&a.messages_since("", 100).unwrap())
            .unwrap();
        let sent = |s: &Store, id: &str| {
            s.message_decide(&owner(), id, true, None).unwrap();
            s.agent_log_entry(&format!("al_{id}_sent"))
                .unwrap()
                .unwrap()
                .sensitive
        };
        assert!(sent(&a, &here));
        assert!(sent(&b, &there));
        assert!(!sent(&a, &open));
        let mut old = a.messages_since("", 100).unwrap();
        for item in old["items"].as_array_mut().unwrap() {
            item.as_object_mut().unwrap().remove("sensitive");
        }
        let c = Store::open_in_memory().unwrap();
        c.messages_apply(&old).unwrap();
        c.lock()
            .execute("UPDATE agent_messages SET status = 'held'", [])
            .unwrap();
        assert!(sent(&c, &open), "not known counts as yes");
    }

    /// THE REPORT IS KEPT TO THE LETTER: only the marker goes, and what set
    /// it apart.
    #[test]
    fn test_only_the_marker_and_its_separators_are_cut() {
        for (said, kept) in [
            ("DONE ./run.sh works", "./run.sh works"),
            ("DONE: ../notes/a.md", "../notes/a.md"),
            ("DONE:/etc/hosts is fine", "/etc/hosts is fine"),
            (
                "DONE. https://example.org/A?b=C",
                "https://example.org/A?b=C",
            ),
            ("DONE --force was needed", "--force was needed"),
            ("DONE: myVar is set", "myVar is set"),
            ("**DONE.** **Twelve** boats", "**Twelve** boats"),
            ("**DONE**: _all_ of it", "_all_ of it"),
            ("NOT DONE — the gate is shut", "the gate is shut"),
            ("DONE - fine", "fine"),
            ("DONE!! 12 boats", "12 boats"),
            ("(DONE) twelve", "twelve"),
            ("DONE:\n- boats\n- cars", "- boats\n- cars"),
            ("DONE.txt is written", "DONE.txt is written"),
            ("DONE", ""),
            ("done", ""),
            ("Twelve boats", "Twelve boats"),
        ] {
            assert_eq!(report_words(said, 100), kept, "{said:?}");
        }
    }

    /// One agent's page reads that agent's part of the index, never the log.
    #[test]
    fn test_an_agents_page_uses_its_index() {
        let s = Store::open_in_memory().unwrap();
        let conn = s.lock();
        for (agent, index) in [
            (Some("ag_x"), "idx_agent_log_agent (agent=? AND at>?)"),
            (None, "idx_agent_log_at (at>?)"),
        ] {
            for sensitive in [true, false] {
                let which = LogFilter {
                    agent: agent.map(String::from),
                    ..Default::default()
                };
                let (sql, mut args) = log_sql(&which, sensitive);
                args.extend([1i64.into(), 0i64.into()]);
                let plan: Vec<String> = conn
                    .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .unwrap()
                    .query_map(rusqlite::params_from_iter(args), |r| r.get(3))
                    .unwrap()
                    .collect::<std::result::Result<_, _>>()
                    .unwrap();
                assert!(plan[0].contains(index), "{plan:?}");
            }
        }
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
