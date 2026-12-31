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

use anyhow::{anyhow, bail, Result};
use rusqlite::OptionalExtension;
use serde_json::json;

use super::agents::task_stamp_sql;
use super::{record_mutation, Actor, ContentLabel, Store};
use crate::time::now_utc;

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
    pub done_when: String,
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
}

const COLS: &str = "id, creator, creator_name, assignee, assignee_name, words, done_when, labels, \
     sensitive, made_in, depth, node, job, status, closed_by, result, created_at, started_at, \
     closed_at";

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

impl Store {
    /// Make one, or say which cap it met.
    pub fn agent_todo_add(&self, actor: &Actor, new: &NewAgentTodo) -> Result<AgentTodoRow> {
        // an agent's tags mean nothing, and a proposal must read as a task
        if super::tasks::extract_hashtags(&new.words)
            .0
            .trim()
            .is_empty()
        {
            bail!("say what the task is");
        }
        too_long("a task", &new.words, TODO_CHARS)?;
        too_long("done_when", &new.done_when, TODO_WHEN_CHARS)?;
        let now = chrono::Utc::now();
        let day_ago =
            (now - chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let now = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut conn = self.lock();
        let conn = conn.transaction()?;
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
        let id = format!("ao_{}", uuid::Uuid::new_v4().simple());
        conn.execute(
            "INSERT INTO agent_todos (id, creator, creator_name, assignee, assignee_name, words,
                 done_when, labels, sensitive, made_in, depth, node, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'open', ?13, ?13)",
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
                under + 1,
                new.node,
                now,
            ],
        )?;
        record_mutation(
            &conn,
            actor,
            "agent_todo_added",
            &format!("agent_todo_added:{id}"),
            &json!({"id": id, "creator": new.creator, "assignee": new.assignee}),
        )?;
        super::journal_row(&conn, actor, "agent_todo", "agent_todos", &id, "create")?;
        let made = todo_in(&conn, &id)?.ok_or_else(|| anyhow!("task vanished after write"))?;
        conn.commit()?;
        Ok(made)
    }

    pub fn agent_todo(&self, id: &str) -> Result<Option<AgentTodoRow>> {
        todo_in(&self.lock(), id)
    }

    /// The open ones and those closed after `since`, newest first. Unguarded:
    /// the caller leaves out what its viewer may not see.
    pub fn agent_todos(&self, since: &str, limit: usize) -> Result<Vec<AgentTodoRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_todos WHERE status = 'open' OR closed_at > ?1
             ORDER BY status = 'open' DESC, COALESCE(closed_at, created_at) DESC, id LIMIT {limit}"
        ))?;
        let rows = stmt.query_map([since], row_to_todo)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// One change to an open one, stamped past its own (a peer that read the
    /// row in this second must still take it). False when it isn't open.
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
        let changed = conn.execute(
            &format!(
                "UPDATE agent_todos SET {set}, updated_at = {} WHERE id = ?1 AND status = 'open'",
                task_stamp_sql(2)
            ),
            all.as_slice(),
        )?;
        if changed == 0 {
            return Ok(false);
        }
        record_mutation(
            &conn,
            actor,
            "agent_todo_changed",
            &format!("agent_todo_changed:{id}:{}", uuid::Uuid::new_v4().simple()),
            &json!({"id": id, "what": what}),
        )?;
        super::journal_row(&conn, actor, "agent_todo", "agent_todos", id, "update")?;
        conn.commit()?;
        Ok(true)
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

    /// End it, once: false when it already ended. `labels`: what the result
    /// carries, kept with what the words do.
    pub fn agent_todo_close(
        &self,
        actor: &Actor,
        id: &str,
        status: &str,
        by: &str,
        result: Option<(&str, &[ContentLabel])>,
    ) -> Result<bool> {
        if !ENDS.contains(&status) {
            bail!("a task doesn't end as {status:?}");
        }
        let Some(row) = self.agent_todo(id)? else {
            return Ok(false);
        };
        let mut labels = row.labels;
        let mut said = None;
        if let Some((text, carries)) = result {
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
            "status = ?3, closed_by = ?4, result = ?5, labels = ?6, closed_at = ?2",
            status,
            &[&status, &by, &said, &labels],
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
    use super::*;
    use crate::paths::Home;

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
        let close = |how| s.agent_todo_close(&actor(), &t.id, how, "ag_one", Some(("ok", &[])));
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
}
