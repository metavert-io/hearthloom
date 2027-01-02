//! WHAT AGENTS ASK FOR (v86, `agent_todos`): a task an agent made for
//! itself, for another agent, or to propose to the owner. The daemon's
//! `agents/own_tasks.rs` decides who may make which; this stores them and
//! holds the caps.
//!
//! A TABLE OF ITS OWN, never rows of `tasks`: everything that reads `tasks`
//! (the Desk, keys with a tasks grant, friends' shares, raw SQL, a node not
//! yet upgraded) reads the owner's list, and an agent's row in it would be
//! one more thing asked of them. A node without the table skips it.
//!
//! THE CAPS ARE CHECKED WHERE THE ROW IS MADE, in its transaction, so calls
//! made at once can't pass them together: `OPEN_TODOS` open per creator,
//! `TODOS_A_DAY` made in any 24 hours, and `TODO_DEPTH`: a task made while
//! its creator works on an agent-made one counts one deeper.
//!
//! WORK SUGGESTED FOR AN AGENT (v92, daemon `agents/suggested.rs`) is one for
//! the owner whose `suggests` says so: the agent's name as it was written, or
//! nothing. That name is never looked up here or while it is kept, so nothing
//! can tell its writer whether there is such an agent.

use anyhow::{anyhow, bail, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use super::agents::task_stamp_sql;
use super::task_note::{split_work, Split};
use super::{record_mutation, Actor, ContentLabel, Store};
use crate::paths::Home;
use crate::time::now_utc;
use crate::{one_line, unseen};

/// The assignee of a task proposed to the owner.
pub const TODO_OWNER: &str = "owner";
/// The most open tasks one agent may have made.
pub const OPEN_TODOS: usize = 10;
/// The most it may make in 24 hours.
pub const TODOS_A_DAY: usize = 20;
/// How deep tasks made while working on agents' tasks may go.
pub const TODO_DEPTH: i64 = 2;
/// The longest task, "done when" and result.
pub const TODO_CHARS: usize = 1000;
pub const TODO_WHEN_CHARS: usize = 300;
/// The longest note of one: what its line leaves out. With it and the line,
/// what another agent is told stays under `TASK_BRIEF_CHARS`.
pub const TODO_NOTE_CHARS: usize = 12_000;
/// What is kept of the name of the agent one suggests.
pub const TODO_SUGGESTS_CHARS: usize = 80;
const RESULT_CHARS: usize = 2000;
/// How long a closed one is kept.
pub const TODO_KEEP_DAYS: i64 = 60;

/// How one ends. `stopped`: the owner or its creator ended it; `taken`: the
/// owner made it theirs.
const ENDS: &[&str] = &["done", "not_done", "failed", "refused", "stopped", "taken"];

#[derive(Debug, Clone, Default)]
pub struct NewAgentTodo {
    /// The agent's id and name: the server's, never the call's.
    pub creator: String,
    pub creator_name: String,
    /// An agent's id (the creator's own: a note to itself) or `TODO_OWNER`.
    pub assignee: String,
    pub assignee_name: String,
    pub words: String,
    /// What is too long for `words`, as it was written.
    pub note: String,
    pub done_when: String,
    /// Work for one of the owner's agents: its name as written, or "".
    pub suggests: Option<String>,
    /// What the words carry, as a message's labels do.
    pub labels: Vec<ContentLabel>,
    /// Made in a run born of a vault-open ask: shown with the vault open.
    pub sensitive: bool,
    /// The one run it was made in, when that can be told.
    pub made_in: Option<String>,
    /// Its creator's running tasks that another agent asked for.
    pub working_on: Vec<String>,
    /// The node that hands it over and closes it.
    pub node: String,
}

#[derive(Debug, Clone)]
pub struct AgentTodoRow {
    pub id: String,
    pub creator: String,
    pub creator_name: String,
    pub assignee: String,
    pub assignee_name: String,
    pub words: String,
    pub done_when: String,
    pub labels: Vec<ContentLabel>,
    pub sensitive: bool,
    pub made_in: Option<String>,
    pub depth: i64,
    pub node: String,
    /// The agent task it became, when it was given to another agent.
    pub job: Option<String>,
    /// `open`, or how it ended (`ENDS`).
    pub status: String,
    /// Who ended it: an agent's id, `TODO_OWNER`, or `system`.
    pub closed_by: Option<String>,
    pub result: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub closed_at: Option<String>,
    /// When THIS node saw it end (`MOVED_AT_DDL`).
    pub moved_at: Option<String>,
    /// Work suggested for an agent: its name as the writer gave it, "" when
    /// none was named. None: no such thing.
    pub suggests: Option<String>,
    /// What is too long for `words`.
    pub note: String,
}

/// `moved_at` — when this node saw a task end, written here or arriving by
/// sync: what "since you last looked" goes by, as for runs and messages
/// (supervision.rs `MOVED_AT_DDL`). Node-local (sync.rs
/// `NODE_LOCAL_COLUMNS`).
pub(crate) const MOVED_AT_DDL: &str = "
    CREATE TRIGGER IF NOT EXISTS agent_todos_moved_ins AFTER INSERT ON agent_todos
        WHEN NEW.moved_at IS NULL AND NEW.status != 'open'
    BEGIN
        UPDATE agent_todos SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;
    CREATE TRIGGER IF NOT EXISTS agent_todos_moved_upd AFTER UPDATE ON agent_todos
        WHEN NEW.moved_at IS NULL AND NEW.status != 'open'
    BEGIN
        UPDATE agent_todos SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;";

/// A PEER'S COPY MEETS OURS (sync.rs `apply_operational`): one that ended
/// stays ended, whatever the stamps, so an open copy never replaces it (None)
/// and an ended copy replaces an open one (`true`). Between two that stand
/// alike the newer wins, as anywhere. Which agent task it became, that it
/// came of the vault, which agent it suggests and its note are facts neither
/// copy can lose: both keep them (a node before v92 sends the last two back
/// missing, or empty once it is updated).
pub(super) fn meet_in(
    conn: &rusqlite::Connection,
    mut theirs: Map<String, Value>,
) -> Result<Option<(Map<String, Value>, bool)>> {
    let id = theirs.get("id").and_then(|v| v.as_str()).unwrap_or("");
    type Facts = (String, Option<String>, i64, Option<String>, String);
    let ours: Option<Facts> = conn
        .query_row(
            "SELECT status, job, sensitive, suggests, note FROM agent_todos WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((status, job, sensitive, suggests, note)) = ours else {
        return Ok(Some((theirs, false)));
    };
    let text = |k: &str| theirs.get(k).and_then(|v| v.as_str()).map(String::from);
    let both_job = job.clone().or(text("job"));
    let both_suggests = suggests.clone().or(text("suggests"));
    let both_note = Some(note.clone())
        .filter(|n| !n.is_empty())
        .or(text("note"))
        .unwrap_or_default();
    let both_sensitive = sensitive.max(
        theirs
            .get("sensitive")
            .and_then(|v| v.as_i64())
            .unwrap_or(1),
    );
    if (&both_job, both_sensitive, &both_suggests, &both_note)
        != (&job, sensitive, &suggests, &note)
    {
        conn.execute(
            "UPDATE agent_todos SET job = ?2, sensitive = ?3, suggests = ?4, note = ?5
             WHERE id = ?1",
            rusqlite::params![id, both_job, both_sensitive, both_suggests, both_note],
        )?;
    }
    let theirs_open = text("status").as_deref() == Some("open");
    theirs.insert("job".into(), json!(both_job));
    theirs.insert("sensitive".into(), json!(both_sensitive));
    theirs.insert("suggests".into(), json!(both_suggests));
    theirs.insert("note".into(), json!(both_note));
    Ok(match (status == "open", theirs_open) {
        (false, true) => None,
        (true, false) => Some((theirs, true)),
        _ => Some((theirs, false)),
    })
}

const COLS: &str = "id, creator, creator_name, assignee, assignee_name, words, done_when, labels, \
     sensitive, made_in, depth, node, job, status, closed_by, result, created_at, started_at, \
     closed_at, moved_at, suggests, note";

fn row_to_todo(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentTodoRow> {
    let labels: String = r.get(7)?;
    let creator: String = r.get(1)?;
    // labels that can't be read reach no one: an unlabelled read of unknown
    // area is refused by the flow check
    let labels = serde_json::from_str::<Vec<ContentLabel>>(&labels)
        .ok()
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| {
            vec![ContentLabel::unlabeled(
                "an agent's task (what it carries couldn't be read)",
                false,
            )]
        });
    Ok(AgentTodoRow {
        id: r.get(0)?,
        creator,
        creator_name: r.get(2)?,
        assignee: r.get(3)?,
        assignee_name: r.get(4)?,
        words: r.get(5)?,
        done_when: r.get(6)?,
        labels,
        sensitive: r.get::<_, i64>(8)? != 0,
        made_in: r.get(9)?,
        depth: r.get(10)?,
        node: r.get(11)?,
        job: r.get(12)?,
        status: r.get(13)?,
        closed_by: r.get(14)?,
        result: r.get(15)?,
        created_at: r.get(16)?,
        started_at: r.get(17)?,
        closed_at: r.get(18)?,
        moved_at: r.get(19)?,
        suggests: r.get(20)?,
        note: r.get(21)?,
    })
}

fn todo_in(conn: &rusqlite::Connection, id: &str) -> Result<Option<AgentTodoRow>> {
    conn.query_row(
        &format!("SELECT {COLS} FROM agent_todos WHERE id = ?1"),
        [id],
        row_to_todo,
    )
    .optional()
    .map_err(Into::into)
}

/// One change to an open one, stamped past its own (a peer that read the row
/// in this second must still take it). False when it isn't open. `params`: its
/// id and the time, then what `set` names from ?3 on.
fn change_in(
    conn: &rusqlite::Connection,
    actor: &Actor,
    id: &str,
    set: &str,
    what: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE agent_todos SET {set}, updated_at = {} WHERE id = ?1 AND status = 'open'",
            task_stamp_sql(2)
        ),
        params,
    )?;
    if changed == 0 {
        return Ok(false);
    }
    record_mutation(
        conn,
        actor,
        "agent_todo_changed",
        &format!("agent_todo_changed:{id}:{}", uuid::Uuid::new_v4().simple()),
        &json!({"id": id, "what": what}),
    )?;
    super::journal_row(conn, actor, "agent_todo", "agent_todos", id, "update")?;
    Ok(true)
}

/// Is this the id of a task an agent made (never one of the owner's)?
pub fn is_agent_todo(id: &str) -> bool {
    id.starts_with("ao_")
}

fn too_long(what: &str, text: &str, most: usize) -> Result<()> {
    if text.chars().count() > most {
        bail!("keep {what} under {most} characters");
    }
    Ok(())
}

/// Write one. The caller checked that it may be made.
fn insert_in(
    conn: &rusqlite::Connection,
    actor: &Actor,
    new: &NewAgentTodo,
    depth: i64,
    at: &str,
) -> Result<String> {
    let id = format!("ao_{}", uuid::Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO agent_todos (id, creator, creator_name, assignee, assignee_name, words,
             done_when, labels, sensitive, made_in, depth, node, status, created_at, updated_at,
             suggests, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'open', ?13, ?13, ?14, ?15)",
        rusqlite::params![
            id,
            new.creator,
            new.creator_name,
            new.assignee,
            new.assignee_name,
            new.words.trim(),
            new.done_when.trim(),
            serde_json::to_string(&new.labels)?,
            new.sensitive as i64,
            new.made_in,
            depth,
            new.node,
            at,
            new.suggests,
            new.note.trim_end(),
        ],
    )?;
    record_mutation(
        conn,
        actor,
        "agent_todo_added",
        &format!("agent_todo_added:{id}"),
        &json!({"id": id, "creator": new.creator, "assignee": new.assignee}),
    )?;
    super::journal_row(conn, actor, "agent_todo", "agent_todos", &id, "create")?;
    Ok(id)
}

/// May this be made now? How deep it goes, or which cap it met.
fn depth_in(
    conn: &rusqlite::Connection,
    new: &NewAgentTodo,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<i64> {
    // an agent's tags mean nothing, and a proposal must read as a task
    if super::tasks::extract_hashtags(&new.words)
        .0
        .trim()
        .is_empty()
    {
        bail!("say what the task is");
    }
    too_long("a task", &new.words, TODO_CHARS)?;
    too_long("its note", &new.note, TODO_NOTE_CHARS)?;
    too_long("done_when", &new.done_when, TODO_WHEN_CHARS)?;
    let day_ago =
        (now - chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (open, today): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(status = 'open'), 0), COALESCE(SUM(created_at > ?2), 0)
         FROM agent_todos WHERE creator = ?1",
        [&new.creator, &day_ago],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if open >= OPEN_TODOS as i64 {
        bail!(
            "you already have {OPEN_TODOS} open tasks, the most an agent may: finish or \
             withdraw one first"
        );
    }
    if today >= TODOS_A_DAY as i64 {
        bail!("you made {TODOS_A_DAY} tasks in the last 24 hours, the most an agent may");
    }
    // what it is working on: the agent-made tasks its runs are for, and
    // its own it said it started
    let mut under: i64 = conn.query_row(
        "SELECT COALESCE(MAX(depth), 0) FROM agent_todos
         WHERE assignee = ?1 AND status = 'open' AND started_at IS NOT NULL",
        [&new.creator],
        |r| r.get(0),
    )?;
    for job in &new.working_on {
        let depth: Option<i64> = conn
            .query_row("SELECT depth FROM agent_todos WHERE job = ?1", [job], |r| {
                r.get(0)
            })
            .optional()?;
        // one whose row isn't here yet could be the deepest
        under = under.max(depth.unwrap_or(TODO_DEPTH));
    }
    if under >= TODO_DEPTH {
        bail!(
            "you are working on a task that came from another agent-made task: tasks go \
             {TODO_DEPTH} deep and no further. Finish this one, or say in your answer what is left"
        );
    }
    Ok(under + 1)
}

/// v92: WORK THAT WAITED AMONG THE PROPOSED MEMORIES (quarantine, kind
/// `assignment`) IS MOVED HERE, each once: its entry says `moved` and keeps
/// what it held. No cap applies, they were let in already. Nothing said
/// whether the vault was open when one was written, and it has been shown
/// with the vault shut since; but one a run born of the vault wrote, which
/// that run's own record tells, goes there.
pub(super) fn take_in_assignments(conn: &rusqlite::Connection) -> Result<usize> {
    conn.execute_batch("SAVEPOINT take_in_assignments")?;
    match move_assignments(conn) {
        Ok(moved) => {
            conn.execute_batch("RELEASE take_in_assignments")?;
            Ok(moved)
        }
        Err(e) => {
            let _ =
                conn.execute_batch("ROLLBACK TO take_in_assignments; RELEASE take_in_assignments");
            Err(e)
        }
    }
}

fn move_assignments(conn: &rusqlite::Connection) -> Result<usize> {
    const CUT: &str = "\n\n(Cut here: it was longer than a task's note can be.)";
    let actor = Actor::new("system:migration");
    let waiting: Vec<(String, String, String, String, bool)> = conn
        .prepare(
            "SELECT id, proposed_at, actor, content, EXISTS (
                 SELECT 1 FROM agent_tasks t
                  WHERE t.sensitive != 0 AND instr(t.outputs, quarantine.id) > 0)
             FROM quarantine WHERE status = 'pending' AND kind = 'assignment'
             ORDER BY proposed_at, id",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut moved = 0;
    for (id, at, by, content, of_vault) in waiting {
        let content: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        let said = |key: &str| unseen::for_model(content[key].as_str().unwrap_or("")).into_owned();
        let words = super::quarantine::words_of(&content);
        let Split { line, rest } = split_work(&unseen::for_model(&words), None, "");
        if line.is_empty() {
            // it asks for nothing
            super::quarantine::decide_in(conn, &actor, &id, "rejected")?;
            continue;
        }
        let mut note = rest.unwrap_or_default();
        if note.chars().count() > TODO_NOTE_CHARS {
            note = note.chars().take(TODO_NOTE_CHARS - CUT.len()).collect();
            note.push_str(CUT);
        }
        let name = one_line(by.trim_start_matches("agent:").trim_start_matches("key:"));
        let new = NewAgentTodo {
            // never one that reads as the owner, or as a note to oneself
            creator: format!("was:{by}"),
            labels: vec![ContentLabel::outside(&format!("what {name} wrote"), true)],
            creator_name: name,
            assignee: TODO_OWNER.into(),
            assignee_name: "the owner".into(),
            words: line,
            note,
            done_when: one_line(&said("done_when"))
                .chars()
                .take(TODO_WHEN_CHARS)
                .collect(),
            suggests: Some(suggested_name(&said("agent"))),
            sensitive: of_vault,
            ..Default::default()
        };
        insert_in(conn, &actor, &new, 1, &at)?;
        super::quarantine::decide_in(conn, &actor, &id, "moved")?;
        moved += 1;
    }
    Ok(moved)
}

/// The name of the agent some work is suggested for, as it is kept.
pub fn suggested_name(written: &str) -> String {
    one_line(&unseen::for_model(written))
        .chars()
        .take(TODO_SUGGESTS_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

impl Store {
    /// Make one, or say which cap it met.
    pub fn agent_todo_add(&self, actor: &Actor, new: &NewAgentTodo) -> Result<AgentTodoRow> {
        let mut made = self.agent_todos_add(actor, std::slice::from_ref(new))?;
        made.pop()
            .ok_or_else(|| anyhow!("task vanished after write"))
    }

    /// Make several, or none of them.
    pub fn agent_todos_add(
        &self,
        actor: &Actor,
        new: &[NewAgentTodo],
    ) -> Result<Vec<AgentTodoRow>> {
        let now = chrono::Utc::now();
        let at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let mut made = Vec::with_capacity(new.len());
        for new in new {
            let depth = depth_in(&conn, new, now)?;
            let id = insert_in(&conn, actor, new, depth, &at)?;
            made.push(todo_in(&conn, &id)?.ok_or_else(|| anyhow!("task vanished after write"))?);
        }
        conn.commit()?;
        Ok(made)
    }

    /// EVERY SUGGESTION THAT WAITS FOR THE OWNER, newest first. Unguarded:
    /// the caller leaves out what its viewer may not see, then counts. The
    /// caps keep them few.
    pub fn agent_todos_suggested(&self) -> Result<Vec<AgentTodoRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_todos
             WHERE status = 'open' AND assignee = ?1 AND suggests IS NOT NULL
             ORDER BY created_at DESC, rowid DESC"
        ))?;
        let rows = stmt.query_map([TODO_OWNER], row_to_todo)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    pub fn agent_todo(&self, id: &str) -> Result<Option<AgentTodoRow>> {
        todo_in(&self.lock(), id)
    }

    /// The open ones and those this node saw end after `since`, newest first.
    /// Unguarded: the caller leaves out what its viewer may not see.
    pub fn agent_todos(&self, since: &str, limit: usize) -> Result<Vec<AgentTodoRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_todos WHERE status = 'open' OR moved_at > ?1
             ORDER BY status = 'open' DESC, COALESCE(moved_at, created_at) DESC, id LIMIT {limit}"
        ))?;
        let rows = stmt.query_map([since], row_to_todo)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// `change_in`, in a transaction of its own.
    fn agent_todo_change(
        &self,
        actor: &Actor,
        id: &str,
        set: &str,
        what: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<bool> {
        let now = now_utc();
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&id, &now];
        all.extend_from_slice(params);
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let changed = change_in(&conn, actor, id, set, what, &all)?;
        conn.commit()?;
        Ok(changed)
    }

    /// Those that ended while the agent task they became goes on: the owner or
    /// the maker ended it before that task was here, or on another node. One
    /// its own agent reported on from the run itself may finish.
    pub fn agent_todos_ended_with_work(&self, job: Option<&str>) -> Result<Vec<AgentTodoRow>> {
        let cols: Vec<String> = COLS.split(',').map(|c| format!("o.{}", c.trim())).collect();
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM agent_tasks t CROSS JOIN agent_todos o ON o.job = t.id
             WHERE t.status IN ('proposed', 'queued', 'running') AND o.status != 'open'
               AND (t.status != 'running' OR o.closed_by IS NOT o.assignee)
               AND (?1 IS NULL OR t.id = ?1)",
            cols.join(", ")
        ))?;
        let rows = stmt.query_map([job], row_to_todo)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// THE OWNER TAKES ONE: a plain task of theirs in these words, with a note
    /// of `origin` (who wrote them, as a note's origin says it), and the end of
    /// this one, or neither. None when it had already ended.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_todo_take(
        &self,
        actor: &Actor,
        home: &Home,
        id: &str,
        words: &str,
        note: Option<&str>,
        done_when: &str,
        scope: &str,
        origin: &str,
    ) -> Result<Option<String>> {
        let Split { line, rest } = split_work(words, note, done_when);
        let now = now_utc();
        self.note_then_task(
            actor,
            home,
            &line,
            rest.as_deref(),
            scope,
            origin,
            |task, note| {
                let mut conn = self.lock();
                let conn = conn.transaction()?;
                let set = "status = 'taken', closed_by = 'owner', closed_at = ?2";
                if !change_in(&conn, actor, id, set, "taken", &[&id, &now])? {
                    return Ok(false);
                }
                super::tasks::insert_plain_task(&conn, actor, task, &line, scope, note)?;
                conn.commit()?;
                Ok(true)
            },
        )
    }

    /// The agent task it became.
    pub fn agent_todo_set_job(&self, actor: &Actor, id: &str, job: &str) -> Result<bool> {
        self.agent_todo_change(actor, id, "job = ?3", "given", &[&job])
    }

    /// Its agent is on it.
    pub fn agent_todo_start(&self, actor: &Actor, id: &str) -> Result<bool> {
        let set = "started_at = COALESCE(started_at, ?2)";
        self.agent_todo_change(actor, id, set, "started", &[])
    }

    /// End it, once: false when it already ended. `result`: what was said, the
    /// labels it carries (kept with what the words do), and whether it was
    /// said in a run born of the vault, which keeps the whole row there.
    pub fn agent_todo_close(
        &self,
        actor: &Actor,
        id: &str,
        status: &str,
        by: &str,
        result: Option<(&str, &[ContentLabel], bool)>,
    ) -> Result<bool> {
        if !ENDS.contains(&status) {
            bail!("a task doesn't end as {status:?}");
        }
        let Some(row) = self.agent_todo(id)? else {
            return Ok(false);
        };
        let mut labels = row.labels;
        let mut said = None;
        let mut sensitive = false;
        if let Some((text, carries, of_vault)) = result {
            sensitive = of_vault;
            said = Some(text.trim().chars().take(RESULT_CHARS).collect::<String>())
                .filter(|t| !t.is_empty());
            for label in carries {
                if !labels.contains(label) {
                    labels.push(label.clone());
                }
            }
        }
        let labels = serde_json::to_string(&labels)?;
        self.agent_todo_change(
            actor,
            id,
            "status = ?3, closed_by = ?4, result = ?5, labels = ?6, closed_at = ?2, \
             sensitive = MAX(sensitive, ?7)",
            status,
            &[&status, &by, &said, &labels, &sensitive],
        )
    }

    /// Delete those closed before `before`: tombstoned, so no peer's copy
    /// brings one back.
    pub fn agent_todos_trim(&self, actor: &Actor, before: &str) -> Result<usize> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM agent_todos WHERE status != 'open' AND closed_at < ?1")?
            .query_map([before], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for id in &ids {
            super::journal_row(&conn, actor, "agent_todo", "agent_todos", id, "delete")?;
            conn.execute("DELETE FROM agent_todos WHERE id = ?1", [id])?;
        }
        if !ids.is_empty() {
            record_mutation(
                &conn,
                actor,
                "agent_todos_trimmed",
                &format!("agent_todos_trimmed:{}", uuid::Uuid::new_v4().simple()),
                &json!({"before": before, "trimmed": ids.len()}),
            )?;
        }
        conn.commit()?;
        Ok(ids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::super::notes::AGENT_ORIGIN;
    use super::*;

    fn actor() -> Actor {
        Actor::new("agent:Scout")
    }

    fn note(words: &str) -> NewAgentTodo {
        NewAgentTodo {
            creator: "ag_one".into(),
            creator_name: "Scout".into(),
            assignee: "ag_one".into(),
            assignee_name: "Scout".into(),
            words: words.into(),
            labels: vec![ContentLabel::outside("a test", true)],
            node: "nd_1".into(),
            ..Default::default()
        }
    }

    fn refused(s: &Store, new: &NewAgentTodo) -> String {
        s.agent_todo_add(&actor(), new).unwrap_err().to_string()
    }

    /// A file 0.5.105 made (v85) has no such table until it is opened here.
    #[test]
    fn test_a_v85_file_gets_the_table() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("db");
        let s = Store::open(&path).unwrap();
        s.lock()
            .execute_batch("DROP TABLE agent_todos; PRAGMA user_version = 85;")
            .unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        s.agent_todo_add(&actor(), &note("still works")).unwrap();
    }

    #[test]
    fn test_the_caps_hold_and_say_which_was_met() {
        let s = Store::open_in_memory().unwrap();
        for i in 0..OPEN_TODOS {
            s.agent_todo_add(&actor(), &note(&format!("n{i}"))).unwrap();
        }
        assert!(refused(&s, &note("one more")).contains("10 open tasks"));
        // another agent's are its own
        let other = NewAgentTodo {
            creator: "ag_two".into(),
            ..note("mine")
        };
        s.agent_todo_add(&actor(), &other).unwrap();
        // closing makes room, until the day's are used
        let close_all = || {
            for t in s.agent_todos("9999", 100).unwrap() {
                s.agent_todo_close(&actor(), &t.id, "done", "ag_one", None)
                    .unwrap();
            }
        };
        close_all();
        for i in OPEN_TODOS..TODOS_A_DAY {
            s.agent_todo_add(&actor(), &note(&format!("n{i}"))).unwrap();
        }
        close_all();
        assert!(refused(&s, &note("again")).contains("20 tasks in the last 24 hours"));
        s.lock()
            .execute(
                "UPDATE agent_todos SET created_at = '2026-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        s.agent_todo_add(&actor(), &note("tomorrow")).unwrap();
        for bad in ["", "  ", "#daily", &"x".repeat(TODO_CHARS + 1)] {
            assert!(s.agent_todo_add(&actor(), &note(bad)).is_err());
        }
    }

    #[test]
    fn test_a_chain_ends_two_deep() {
        let s = Store::open_in_memory().unwrap();
        let first = s.agent_todo_add(&actor(), &note("first")).unwrap();
        assert_eq!(first.depth, 1);
        // a note it hasn't started doesn't count
        assert_eq!(
            s.agent_todo_add(&actor(), &note("beside")).unwrap().depth,
            1
        );
        s.agent_todo_set_job(&actor(), &first.id, "at_1").unwrap();
        let for_job = |job: &str| NewAgentTodo {
            working_on: vec![job.into()],
            ..note("next")
        };
        let second = s.agent_todo_add(&actor(), &for_job("at_1")).unwrap();
        assert_eq!(second.depth, 2);
        s.agent_todo_set_job(&actor(), &second.id, "at_2").unwrap();
        assert!(refused(&s, &for_job("at_2")).contains("2 deep"));
        // a run whose row hasn't come yet counts as the deepest
        assert!(refused(&s, &for_job("at_unknown")).contains("2 deep"));
        // nor does ending the task mid-run start a new chain
        s.agent_todo_close(&actor(), &second.id, "done", "ag_one", None)
            .unwrap();
        assert!(refused(&s, &for_job("at_2")).contains("2 deep"));
        // started ones count without a run
        assert!(s.agent_todo_start(&actor(), &first.id).unwrap());
        assert_eq!(s.agent_todo_add(&actor(), &note("more")).unwrap().depth, 2);
    }

    #[test]
    fn test_one_ends_once() {
        let s = Store::open_in_memory().unwrap();
        let t = s.agent_todo_add(&actor(), &note("x")).unwrap();
        let close =
            |how| s.agent_todo_close(&actor(), &t.id, how, "ag_one", Some(("ok", &[], false)));
        assert!(close("gone").is_err());
        assert!(close("done").unwrap());
        assert!(!close("not_done").unwrap());
        assert!(!s.agent_todo_start(&actor(), &t.id).unwrap());
        let t = s.agent_todo(&t.id).unwrap().unwrap();
        assert_eq!(
            (t.status.as_str(), t.result.as_deref()),
            ("done", Some("ok"))
        );
    }

    /// Two nodes: made on one, ended on the other in the same second, and
    /// trimmed for good. The owner's list never holds one, so a node that
    /// doesn't know the table shows nothing new.
    #[test]
    fn test_agents_tasks_sync_between_two_nodes() {
        let tmp = tempfile::tempdir().unwrap();
        let node = |name: &str| {
            let home = Home::at(tmp.path().join(name));
            home.init().unwrap();
            (Store::open_in_memory().unwrap(), home)
        };
        let ((a, home_a), (b, home_b)) = (node("a"), node("b"));
        let t = a
            .agent_todo_add(&actor(), &note("count the boats"))
            .unwrap();
        let page = a.export_operational(&home_a).unwrap();
        assert_eq!(page["tasks"], json!([]), "never a row of the owner's list");
        b.apply_operational(&home_b, &page).unwrap();
        assert!(b.list_tasks(None, 100).unwrap().is_empty());
        let there = b.agent_todo(&t.id).unwrap().unwrap();
        assert_eq!((there.words.as_str(), there.depth), ("count the boats", 1));
        assert!(b
            .agent_todo_close(&actor(), &t.id, "stopped", TODO_OWNER, None)
            .unwrap());
        let back = b.export_operational(&home_b).unwrap();
        a.apply_operational(&home_a, &back).unwrap();
        assert_eq!(a.agent_todo(&t.id).unwrap().unwrap().status, "stopped");
        // the earlier copy doesn't open it again
        b.apply_operational(&home_b, &page).unwrap();
        assert_eq!(b.agent_todo(&t.id).unwrap().unwrap().status, "stopped");
        // trimmed here, a peer's copy doesn't bring it back
        assert_eq!(a.agent_todos_trim(&actor(), "9999").unwrap(), 1);
        a.lock()
            .execute("UPDATE op_journal SET ts = '9999' WHERE op = 'delete'", [])
            .unwrap();
        a.apply_operational(&home_a, &back).unwrap();
        assert!(a.agent_todo(&t.id).unwrap().is_none());
        // a node without the table takes the rest of the page
        b.lock().execute("DROP TABLE agent_todos", []).unwrap();
        b.apply_operational(&home_b, &page).unwrap();
    }

    struct Node(Store, Home);

    impl Node {
        fn page(&self) -> Value {
            self.0.export_operational(&self.1).unwrap()
        }

        fn takes(&self, page: &Value) {
            self.0.apply_operational(&self.1, page).unwrap();
        }

        fn todo(&self, id: &str) -> AgentTodoRow {
            self.0.agent_todo(id).unwrap().unwrap()
        }

        fn sql(&self, sql: &str) {
            self.0.lock().execute_batch(sql).unwrap();
        }
    }

    fn two_nodes(tmp: &tempfile::TempDir) -> (Node, Node) {
        let node = |name: &str| {
            let home = Home::at(tmp.path().join(name));
            home.init().unwrap();
            Node(Store::open_in_memory().unwrap(), home)
        };
        (node("a"), node("b"))
    }

    /// ENDED STAYS ENDED ACROSS SYNC, whatever the stamps: an open copy
    /// touched later neither reopens it nor outlives the end, and what each
    /// copy knew of its work and of the vault is kept by both.
    #[test]
    fn test_an_ended_one_stays_ended_whatever_the_stamps() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = two_nodes(&tmp);
        let t = a.0.agent_todo_add(&actor(), &note("x")).unwrap();
        b.takes(&a.page());
        // ended on one; on the other, later, it was handed over
        assert!(a
            .0
            .agent_todo_close(&actor(), &t.id, "stopped", TODO_OWNER, None)
            .unwrap());
        b.0.agent_todo_set_job(&actor(), &t.id, "at_1").unwrap();
        b.sql("UPDATE agent_todos SET updated_at = '2099-01-01T00:00:00Z', sensitive = 1");
        let (ended, open) = (a.page(), b.page());
        a.takes(&open);
        b.takes(&ended);
        for node in [&a, &b] {
            let now = node.todo(&t.id);
            assert_eq!(
                (now.status.as_str(), now.job.as_deref(), now.sensitive),
                ("stopped", Some("at_1"), true)
            );
        }
        // trimmed on one, an open copy elsewhere goes too and never returns
        let u = a.0.agent_todo_add(&actor(), &note("y")).unwrap();
        b.takes(&a.page());
        b.sql("UPDATE agent_todos SET updated_at = '2099-01-01T00:00:00Z'");
        a.0.agent_todo_close(&actor(), &u.id, "done", "ag_one", None)
            .unwrap();
        a.0.agent_todos_trim(&actor(), "9999").unwrap();
        a.takes(&b.page());
        assert!(a.0.agent_todo(&u.id).unwrap().is_none());
        let deletes = a.0.journal_export(0, 1000).unwrap();
        b.0.apply_journal(&Actor::new("peer:a"), &deletes).unwrap();
        assert!(b.0.agent_todo(&u.id).unwrap().is_none());
    }

    /// WHEN THIS NODE SAW IT END is its own: never sent, stamped on arrival,
    /// and kept when a later copy of the row comes.
    #[test]
    fn test_when_it_was_seen_to_end_is_this_nodes_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = two_nodes(&tmp);
        let t = a.0.agent_todo_add(&actor(), &note("x")).unwrap();
        assert!(a.todo(&t.id).moved_at.is_none());
        a.0.agent_todo_close(&actor(), &t.id, "done", "ag_one", None)
            .unwrap();
        a.sql("UPDATE agent_todos SET closed_at = '2026-01-01T00:00:00Z', moved_at = '2026-01-01T00:00:00Z'");
        let page = a.page();
        assert!(!page["agent_todos"].to_string().contains("moved_at"));
        b.takes(&page);
        assert!(b.todo(&t.id).moved_at.unwrap().as_str() > "2026-01-02");
        assert_eq!(b.0.agent_todos("2026-06-01", 10).unwrap().len(), 1);
        b.sql("UPDATE agent_todos SET moved_at = '2026-02-02T00:00:00Z'");
        a.sql("UPDATE agent_todos SET updated_at = '2099-01-01T00:00:00Z'");
        b.takes(&a.page());
        assert!(b.page()["agent_todos"].to_string().contains("2099-01-01"));
        assert_eq!(
            b.todo(&t.id).moved_at.as_deref(),
            Some("2026-02-02T00:00:00Z")
        );
    }

    /// THE OWNER TAKES ONE WHOLE OR NOT AT ALL: the task and the end are one
    /// transaction, and its words are never read for #tags.
    #[test]
    fn test_taking_one_is_all_or_nothing_and_its_tags_are_words() {
        let s = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("home"));
        home.init().unwrap();
        let note = Some("Ask for Priya.");
        let take = |id: &str| {
            s.agent_todo_take(
                &owner,
                &home,
                id,
                "Call #daily #today",
                note,
                "",
                "personal",
                AGENT_ORIGIN,
            )
        };
        let notes = || s.list_notes(None, 10).unwrap();
        let t = s.agent_todo_add(&actor(), &self::note("x")).unwrap();
        // the task can't be written: the row stays open, and no note is left
        s.lock()
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON tasks
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        assert!(take(&t.id).is_err());
        assert_eq!(s.agent_todo(&t.id).unwrap().unwrap().status, "open");
        assert!(notes().is_empty());
        s.lock().execute_batch("DROP TRIGGER full;").unwrap();
        let task = take(&t.id).unwrap().unwrap();
        let task = s.task(&task).unwrap().unwrap();
        assert_eq!(task.description, "Call #daily #today");
        assert!(task.tags.is_empty(), "{:?}", task.tags);
        assert_eq!(task.frequency, "one-time");
        assert_eq!(notes().len(), 1);
        assert_eq!(task.linked_note.as_deref(), Some(notes()[0].id.as_str()));
        assert_eq!(notes()[0].origin, AGENT_ORIGIN, "its words are an agent's");
        // ended already: no second task, and no second note
        assert!(take(&t.id).unwrap().is_none());
        assert_eq!(s.list_tasks(None, 10).unwrap().len(), 1);
        assert_eq!(notes().len(), 1);
    }

    fn suggestion(words: &str, agent: &str, note: &str) -> NewAgentTodo {
        NewAgentTodo {
            assignee: TODO_OWNER.into(),
            suggests: Some(agent.into()),
            note: note.into(),
            ..self::note(words)
        }
    }

    /// Several are made together or not at all, by the same caps.
    #[test]
    fn test_several_are_made_or_none() {
        let s = Store::open_in_memory().unwrap();
        let many = |n: usize| vec![suggestion("Draft it", "Coder", ""); n];
        assert!(s.agent_todos_add(&actor(), &many(OPEN_TODOS + 1)).is_err());
        assert!(s.agent_todos_suggested().unwrap().is_empty());
        let most = "x".repeat(TODO_NOTE_CHARS);
        let long = suggestion("Draft it", "Coder", &format!("{most}x"));
        assert!(refused(&s, &long).contains("its note under 12000"));
        s.agent_todo_add(&actor(), &suggestion("Draft it", "Coder", &most))
            .unwrap();
        s.agent_todos_add(&actor(), &many(OPEN_TODOS - 1)).unwrap();
        // one named for nobody is work all the same; a plain proposal isn't
        assert_eq!(s.agent_todos_suggested().unwrap().len(), OPEN_TODOS);
        let of = |who: &str, suggests: Option<&str>| NewAgentTodo {
            creator: who.into(),
            suggests: suggests.map(String::from),
            ..suggestion("Draft it", "", "")
        };
        s.agent_todo_add(&actor(), &of("ag_two", Some(""))).unwrap();
        s.agent_todo_add(&actor(), &of("ag_two", None)).unwrap();
        assert_eq!(s.agent_todos_suggested().unwrap().len(), OPEN_TODOS + 1);
    }

    /// A NODE BEFORE v92 has no column for the agent or the note. Whatever it
    /// sends back, and once it is updated too, neither is lost here.
    #[test]
    fn test_what_an_older_node_sends_back_loses_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = two_nodes(&tmp);
        let new = suggestion("Draft it", "Coder", "All of it.");
        let t = a.0.agent_todo_add(&actor(), &new).unwrap();
        let change = |page: &Value, with: &[(&str, Value)]| {
            let mut page = page.clone();
            let row = page["agent_todos"][0].as_object_mut().unwrap();
            for (k, v) in with {
                match v {
                    Value::Bool(false) => row.remove(*k),
                    v => row.insert(k.to_string(), v.clone()),
                };
            }
            page
        };
        let whole = |n: &Node| {
            let t = n.todo(&t.id);
            (t.status, t.suggests, t.note)
        };
        let is = |status: &str| (status.into(), Some("Coder".into()), "All of it.".into());
        let (later, gone) = (json!("2099-01-01T00:00:00Z"), json!(false));
        let older = [("suggests", gone.clone()), ("note", gone)];
        let updated = [("suggests", Value::Null), ("note", json!(""))];
        // touched there, then there after its update
        for lacks in [&older, &updated] {
            let mut with = lacks.to_vec();
            with.push(("updated_at", later.clone()));
            a.takes(&change(&a.page(), &with));
            assert_eq!(whole(&a), is("open"));
        }
        // a node that had it from the older one first has all of it once the
        // maker's own copy comes, of the same second or not
        for lacks in [&older, &updated] {
            b.sql("DELETE FROM agent_todos");
            b.takes(&change(&a.page(), lacks.as_slice()));
            assert_eq!(b.todo(&t.id).note, "");
            b.takes(&a.page());
            assert_eq!(whole(&b), is("open"));
        }
        // ended there
        let mut with = older.to_vec();
        with.push(("status", json!("stopped")));
        a.takes(&change(&a.page(), &with));
        assert_eq!(whole(&a), is("stopped"));
        assert!(a.0.agent_todos_suggested().unwrap().is_empty());
    }

    /// v92 MOVES THE WORK THAT WAITED IN QUARANTINE, each once, whatever the
    /// caps, and nothing else of it.
    #[test]
    fn test_work_waiting_in_quarantine_is_moved_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("db");
        let s = Store::open(&path).unwrap();
        let planner = Actor::new("agent:key:Planner");
        let memory = [json!({"kind": "memory", "text": "Prefers tea"})];
        s.propose_memories(&planner, &memory).unwrap();
        let waits = |id: &str, by: &str, status: &str, content: Value| {
            let sql = "INSERT INTO quarantine (id, proposed_at, actor, kind, content, status)
                       VALUES (?1, '2026-12-01T00:00:00Z', ?2, 'assignment', ?3, ?4)";
            let row = rusqlite::params![id, by, content.to_string(), status];
            s.lock().execute(sql, row).unwrap();
        };
        let long = format!("Plan the fair\u{200b}. {}", "Ask around. ".repeat(40));
        let asked = json!({"text": long, "agent": "Coder\nx", "done_when": "it is\nplanned"});
        waits("qr_long", "agent:key:Planner", "pending", asked);
        for n in 0..TODOS_A_DAY + 1 {
            let asked = json!({"text": format!("Step {n} of it")});
            waits(&format!("qr_{n}"), "agent:key:Planner", "pending", asked);
        }
        waits(
            "qr_owner",
            "owner",
            "pending",
            json!({"request": "Prune it"}),
        );
        waits("qr_empty", "agent:x", "pending", json!({"text": " "}));
        waits(
            "qr_old",
            "agent:x",
            "rejected",
            json!({"text": "Buy a boat"}),
        );
        let huge = json!({"text": "word ".repeat(9000)});
        waits("qr_huge", "agent:x", "pending", huge);
        waits(
            "qr_vault",
            "agent:x",
            "pending",
            json!({"text": "See the doctor"}),
        );
        // the run that wrote the last one was born of the vault
        let run = s
            .create_agent_task(&planner, None, None, "r", "b", &[], None, true)
            .unwrap();
        s.add_agent_task_output(&run.id, "proposal", "qr_vault")
            .unwrap();
        s.lock()
            .execute_batch(
                "ALTER TABLE agent_todos DROP COLUMN suggests;
                 ALTER TABLE agent_todos DROP COLUMN note;
                 PRAGMA user_version = 91;",
            )
            .unwrap();
        drop(s);

        let s = Store::open(&path).unwrap();
        let moved = s.agent_todos_suggested().unwrap();
        assert_eq!(moved.len(), TODOS_A_DAY + 5);
        let with = |words: &str| moved.iter().find(|t| t.words.starts_with(words)).unwrap();
        let plan = with("Plan the fair");
        assert_eq!(plan.words, "Plan the fair");
        assert!(plan.note.starts_with("Ask around. Ask"), "{}", plan.note);
        assert_eq!(plan.suggests.as_deref(), Some("Coder x"));
        assert_eq!(plan.done_when, "it is planned");
        assert_eq!(plan.creator_name, "Planner");
        assert_eq!(plan.created_at, "2026-12-01T00:00:00Z");
        assert!(plan.labels[0].outside && plan.labels[0].open_while_locked());
        assert!(!plan.sensitive && with("See the doctor").sensitive);
        let pruned = with("Prune it");
        assert_ne!(pruned.creator, TODO_OWNER);
        assert_eq!(pruned.suggests.as_deref(), Some(""));
        let huge = with("word");
        assert_eq!(huge.note.chars().count(), TODO_NOTE_CHARS);
        assert!(huge.note.ends_with("can be.)"));
        // they leave the review queue and its count, and were never decided
        let pending = s.quarantine_pending(100).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "memory");
        assert_eq!(s.counts().unwrap().quarantine_pending, 1);
        let decided = s.resolved_memories(100).unwrap();
        let decided: Vec<_> = decided.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(decided.len(), 2, "{decided:?}");
        assert!(decided.contains(&"qr_empty") && decided.contains(&"qr_old"));
        let kept = s.quarantine_entry("qr_huge").unwrap().unwrap();
        assert_eq!(kept.status, "moved");
        assert!(kept.content["text"].as_str().unwrap().len() > 40_000);

        // and again, as with a file whose version was put back
        s.lock().execute_batch("PRAGMA user_version = 91;").unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        assert_eq!(s.agent_todos_suggested().unwrap().len(), moved.len());
    }
}
