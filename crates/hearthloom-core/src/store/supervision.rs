//! SUPERVISION (v80; daemon `agents/supervision.rs`): the owner's view over
//! every agent, and the STOP SWITCH.
//!
//! The stop is part of an agent's governance row (`governance.stop`, JSON
//! `{"stopped", "why", "by"}`), beside its policy, clearance and charter:
//! synced on the agents leg and journaled with them, last-writer-wins by
//! ITS OWN stamp (`governance.stop_at`, `stop_lww` — the charter's stamp
//! rules: a stamp a node doesn't take changes nothing, one held that doesn't
//! count loses to any taken, a tie goes to the stop). A policy edit's
//! `updated_at` never moves it, and a stop never touches `updated_at`, so an
//! older node's row — which carries no stop — never starts a stopped agent
//! again. It FAILS CLOSED: a stop that can't be read reads as stopped
//! (`AgentStop::from_stored`, and its SQL twin `stopped_sql`).
//!
//! Stopping (`Store::agent_stop_set`, one transaction): the stop is stored,
//! every task of the agent that hasn't ended — proposed, queued, running —
//! is cancelled (a running one's bridge sees it and kills its process,
//! procedures' whole process groups included), the approvals waiting on
//! them are denied, and its standing orders are paused (journaled, their
//! unstarted runs cancelled). From then nothing of it starts anywhere:
//! `start_agent_task` cancels a task of a stopped agent in the same store
//! operation as the start, and `ORDER_STANDS` makes no run of its orders.
//! The node that hosts it, hearing the stop by sync, ends whatever is still
//! open there on its next tick and pauses its orders still on — those the
//! stopping node never held too (`agent_stop_enforce`). Starting it again
//! stores `{"stopped": false}` under a later stamp; its orders stay paused
//! until the owner resumes them.
//!
//! The roster and the digest read through the guards (`episode_guard`,
//! `scope_guard`, `sensitive`), each statement narrowed by an index — never
//! a scan of the tasks, messages, entries or memories per agent
//! (`test_the_supervision_reads_search_indexes`).

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::agents::{row_to_task, AgentTaskRow, TASK_COLS};
use super::charters::{takes_stamp, valid_stamp};
use super::clearance::{agent_id_shaped, governance_row_for, ContentLabel};
use super::coordination::{row_to_message, MESSAGE_COLS};
use super::{record_mutation, Actor, Store};
use crate::time::now_utc;

/// Why a task of a stopped agent was cancelled (its card says so).
pub const STOPPED_WHY: &str = "its agent is stopped";

/// The longest reason the owner can give a stop.
pub const STOP_WHY_CHARS: usize = 200;

/// An agent's stop as stored, with its own stamp.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AgentStop {
    pub stopped: bool,
    /// Why, in the owner's words (or the default sentence).
    #[serde(default)]
    pub why: String,
    /// Who: the server-named actor of the stop or the start.
    #[serde(default)]
    pub by: String,
    /// Its own stamp (`governance.stop_at`) — not part of the stored JSON.
    #[serde(skip)]
    pub at: String,
}

impl AgentStop {
    /// Read a stored stop. FAILS CLOSED: anything but an object whose
    /// `stopped` is `false` reads as stopped (`stopped_sql` says the same).
    pub fn from_stored(raw: &str, at: &str) -> Self {
        let value: serde_json::Value = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
        let stopped = value.get("stopped") != Some(&serde_json::Value::Bool(false));
        let text = |k: &str| {
            value
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(STOP_WHY_CHARS)
                .collect::<String>()
        };
        AgentStop {
            stopped,
            why: if stopped && !value.is_object() {
                "its stop couldn't be read".into()
            } else {
                text("why")
            },
            by: text("by"),
            at: at.to_string(),
        }
    }

    fn stored(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
}

/// SQL: does governance row `alias` hold a stop — anything but
/// `{"stopped": false}` (fails closed, as `AgentStop::from_stored`).
pub(crate) fn stopped_sql(alias: &str) -> String {
    format!(
        "{alias}.stop IS NOT NULL
                   AND (json_valid({alias}.stop) = 0 OR json_type({alias}.stop, '$.stopped') IS NOT 'false')"
    )
}

/// Is this agent stopped? Read inside the caller's store operation.
pub(crate) fn stopped_in(conn: &rusqlite::Connection, agent_id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT 1 FROM governance g WHERE g.id = ?1 AND {}",
                stopped_sql("g")
            ),
            [agent_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Of two stops stamped alike, does `incoming` win over `held`? The stop
/// does (a tie never starts an agent another node stopped in the same
/// second), then the greater stored form — every node keeps the same one.
fn tie_wins(incoming: &str, held: &str) -> bool {
    let (i, h) = (
        AgentStop::from_stored(incoming, "").stopped,
        AgentStop::from_stored(held, "").stopped,
    );
    match (i, h) {
        (true, false) => true,
        (false, true) => false,
        _ => incoming > held,
    }
}

/// THE STOP'S OWN LAST-WRITER-WINS — the charter's rule (`charter_lww`) for
/// the stop: store `raw`, stamped `at`, when it is newer than the stop held
/// (none held, a later stamp, or on an equal stamp the stop over the start,
/// then the greater stored form). The policy, clearance and charter beside
/// it, and `updated_at`, are never read or touched. A stamp this node
/// doesn't take (`takes_stamp`) changes nothing; one held that doesn't
/// count (`valid_stamp`) loses to any it takes. The row must exist. The
/// number of rows changed.
pub(crate) fn stop_lww(
    conn: &rusqlite::Connection,
    agent_id: &str,
    raw: &str,
    at: &str,
) -> Result<usize> {
    let held: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT stop, stop_at FROM governance WHERE id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((stop, held_at)) = held else {
        return Ok(0);
    };
    if !takes_stamp(at) {
        return Ok(0);
    }
    let held_at = held_at.filter(|h| valid_stamp(h));
    let newer = match (stop.as_deref(), held_at.as_deref()) {
        (Some(stop), Some(held_at)) => at > held_at || (at == held_at && tie_wins(raw, stop)),
        _ => true,
    };
    if !newer {
        return Ok(0);
    }
    Ok(conn.execute(
        "UPDATE governance SET stop = ?2, stop_at = ?3 WHERE id = ?1",
        rusqlite::params![agent_id, raw, at],
    )?)
}

/// What stopping an agent did here.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StopOutcome {
    pub stop: AgentStop,
    /// The tasks it cancelled (every one that hadn't ended).
    pub cancelled: Vec<String>,
    /// Of those, the ones that were running (their bridges stop them; the
    /// daemon also takes back their callback tokens).
    pub running: Vec<String>,
    /// The standing orders it paused.
    pub orders_paused: usize,
    /// The approvals it denied (waiting on the tasks it cancelled).
    pub approvals_denied: usize,
}

/// What the host's side of a stop ended (`agent_stop_enforce`).
#[derive(Debug, Clone, Default)]
pub struct Enforced {
    /// The tasks it cancelled.
    pub cancelled: Vec<String>,
    /// Of those, the ones that were running.
    pub running: Vec<String>,
    /// The standing orders it paused.
    pub orders_paused: usize,
}

/// End every task of a stopped agent that hasn't ended — cancelled, saying
/// why, journaled — and deny the approvals waiting on them. Inside the
/// caller's transaction. The ids cancelled, and those that were running.
fn end_open_tasks(
    conn: &rusqlite::Connection,
    actor: &Actor,
    agent_id: &str,
    why: &str,
) -> Result<(Vec<String>, Vec<String>, usize)> {
    let open: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(OPEN_TASKS_OF_AGENT)?;
        let rows = stmt.query_map([agent_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let mut cancelled = Vec::new();
    let mut running = Vec::new();
    let mut denied = 0;
    for (id, status, updated_at) in open {
        let Some(settled) = end_open_task(conn, actor, &id, &updated_at, why)? else {
            continue;
        };
        denied += settled;
        if status == "running" {
            running.push(id.clone());
        }
        cancelled.push(id);
    }
    Ok((cancelled, running, denied))
}

/// End one task that hasn't ended (`updated_at` its stamp) and deny the
/// approvals waiting on it: how many, or None when it had ended. Inside the
/// caller's transaction.
fn end_open_task(
    conn: &rusqlite::Connection,
    actor: &Actor,
    id: &str,
    updated_at: &str,
    why: &str,
) -> Result<Option<usize>> {
    let now = now_utc();
    let mut denied = 0;
    // each row stamped past its own stamp (`stamp_after`): the agents leg
    // takes a row only when strictly newer, and stamps have whole seconds —
    // a cancellation in the second of the row's last write would never
    // reach a peer that holds that write
    let changed = conn.execute(
        "UPDATE agent_tasks SET status = 'cancelled', error = ?2, updated_at = ?4,
                 finished_at = ?3
             WHERE id = ?1 AND status IN ('proposed', 'queued', 'running')",
        rusqlite::params![id, why, now, super::repair::stamp_after(updated_at)],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    super::journal_row(conn, actor, "agent_task", "agent_tasks", id, "update")?;
    super::agent_log::log_task(conn, actor, id, "")?;
    let waiting: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, updated_at FROM agent_approvals
                 WHERE task_id = ?1 AND status = 'pending'",
        )?;
        let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    for (approval, updated_at) in waiting {
        conn.execute(
            "UPDATE agent_approvals SET status = 'denied', decided_by = ?2, decided_at = ?3,
                     updated_at = ?4
                 WHERE id = ?1 AND status = 'pending'",
            rusqlite::params![
                approval,
                actor.actor,
                now,
                super::repair::stamp_after(&updated_at)
            ],
        )?;
        super::journal_row(
            conn,
            actor,
            "agent_approval",
            "agent_approvals",
            &approval,
            "update",
        )?;
        denied += 1;
    }
    Ok(Some(denied))
}

/// An agent's tasks that haven't ended — `idx_agent_tasks_agent`, then the
/// rows whose status says so. `?1` agent.
const OPEN_TASKS_OF_AGENT: &str = "SELECT id, status, updated_at FROM agent_tasks
     WHERE agent_id = ?1 AND finished_at IS NULL
       AND status IN ('proposed', 'queued', 'running')";

/// One agent's running tasks, all of them (`idx_agent_tasks_agent`), after
/// the caller's `SELECT …`. `?1` agent, `?2` include the tasks born of a
/// vault-open ask.
const RUNNING_OF_AGENT: &str = "FROM agent_tasks
     WHERE agent_id = ?1 AND finished_at IS NULL AND status = 'running'
       AND (?2 OR sensitive = 0)
     ORDER BY created_at";

/// One agent's tasks waiting to run or for the owner's OK
/// (`idx_agent_tasks_agent`), after the caller's `SELECT …`; the caller adds
/// the order and the limit, or counts. `?1` agent, `?2` as above.
const WAITING_OF_AGENT: &str = "FROM agent_tasks
     WHERE agent_id = ?1 AND finished_at IS NULL AND status IN ('proposed', 'queued')
       AND (?2 OR sensitive = 0)";

/// Every running task (`idx_agent_tasks_status`). `?1` as above.
const RUNNING_ALL: &str = "FROM agent_tasks
     WHERE status = 'running' AND (?1 OR sensitive = 0)
     ORDER BY created_at";

/// Queued tasks that look stuck: waiting for a stated reason, or untouched
/// since `?2` (`idx_agent_tasks_status`). `?1` as above.
const STUCK_QUEUED: &str = "FROM agent_tasks
     WHERE status = 'queued' AND (?1 OR sensitive = 0)
       AND (substr(error, 1, 7) = 'waiting' OR updated_at < ?2)";

/// WHEN THIS NODE SAW A ROW MOVE (`moved_at`, v80): a run finish — done or
/// failed — and a message settle a thread — settling, sent — each stamped
/// here, in whole seconds as the digest's marks are, when the row ENTERS
/// that state: written here, or arriving by sync (a peer's copy, inserted or
/// updated into it). Never again after: a later write — a read, an
/// acknowledgement, a filing, a peer's newer copy — leaves it, so nothing
/// the owner looked at comes back (why it isn't `synced_at`, which moves on
/// every write). The digest pages what moved by it, NEVER by the sending
/// node's event times: a run finished elsewhere at 10:00, looked past here at
/// 11:00 and synced at 12:00 moved here at 12:00. Node-local: no leg sends
/// it — the agents leg names its columns, the messages leg `MESSAGE_COLS` —
/// and a peer's copy of a message, which replaces the row
/// (`messages_apply`), keeps the stamp held here. Made by the v80 migration
/// (store/mod.rs), which stamps the rows that moved before it with their
/// own event times.
pub(crate) const MOVED_AT_DDL: &str = "
    CREATE INDEX IF NOT EXISTS idx_agent_tasks_moved ON agent_tasks(moved_at);
    CREATE TRIGGER IF NOT EXISTS agent_tasks_moved_ins AFTER INSERT ON agent_tasks
        WHEN NEW.moved_at IS NULL AND NEW.status IN ('done', 'failed')
         AND NEW.finished_at IS NOT NULL
    BEGIN
        UPDATE agent_tasks SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;
    CREATE TRIGGER IF NOT EXISTS agent_tasks_moved_upd AFTER UPDATE OF status, finished_at
        ON agent_tasks
        WHEN NEW.moved_at IS NULL AND NEW.status IN ('done', 'failed')
         AND NEW.finished_at IS NOT NULL
         AND NOT (OLD.status IN ('done', 'failed') AND OLD.finished_at IS NOT NULL)
    BEGIN
        UPDATE agent_tasks SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;
    CREATE TRIGGER IF NOT EXISTS agent_messages_moved_ins AFTER INSERT ON agent_messages
        WHEN NEW.moved_at IS NULL AND NEW.settles = 1 AND NEW.status = 'sent'
    BEGIN
        UPDATE agent_messages SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;
    CREATE TRIGGER IF NOT EXISTS agent_messages_moved_upd AFTER UPDATE OF status, settles
        ON agent_messages
        WHEN NEW.moved_at IS NULL AND NEW.settles = 1 AND NEW.status = 'sent'
         AND NOT (OLD.settles = 1 AND OLD.status = 'sent')
    BEGIN
        UPDATE agent_messages SET moved_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE rowid = NEW.rowid;
    END;";

/// AN AGENT'S RUNS THAT ENDED IN A SPAN — what its roster card counts for
/// the month (`agent_month_runs`): its tasks whose `finished_at` falls in
/// [`?2`, `?3`), by `idx_agent_tasks_agent` (agent, finished_at) — a seek to
/// the span, never the agent's earlier history — by how each ended, and how
/// many the owner was asked about: an approval not decided by
/// `GOVERNANCE_DECIDER` (each task's approvals by `idx_agent_approvals_task`),
/// or a message or board entry it wrote that was held for the owner's OK
/// (`agent_tasks.held_writes`, v81 — a count kept with the write, that only
/// grows: the owner's decision changes the write's status, never the count;
/// never the task's `outputs`, which is what the run WROTE and stops at 200
/// entries) — this repeats `GOVERNANCE_DECIDER`'s value. Every way a task
/// ends sets `finished_at` (done, failed, cancelled, refused); one still open
/// isn't counted. `?4` include the tasks born of a vault-open ask, `?5` the
/// reason a stop gives (`STOPPED_WHY`).
const MONTH_RUNS: &str = "SELECT COUNT(*),
            COALESCE(SUM(t.status = 'done'), 0),
            COALESCE(SUM(t.status = 'failed'), 0),
            COALESCE(SUM(t.status = 'cancelled'), 0),
            COALESCE(SUM(t.status = 'cancelled' AND t.error = ?5), 0),
            COALESCE(SUM(t.status = 'refused'), 0),
            COALESCE(SUM(t.held_writes > 0
                         OR EXISTS (SELECT 1 FROM agent_approvals a INDEXED BY idx_agent_approvals_task
                                     WHERE a.task_id = t.id
                                       AND a.decided_by IS NOT 'system:governance')), 0)
     FROM agent_tasks t INDEXED BY idx_agent_tasks_agent
     WHERE t.agent_id = ?1 AND t.finished_at >= ?2 AND t.finished_at < ?3
       AND t.status IN ('done', 'failed', 'cancelled', 'refused')
       AND (?4 OR t.sensitive = 0)";

/// The v81 migration's move: what an earlier build of v80 noted in a task's
/// `outputs` of its writes held for the owner (entries of kind `message held
/// for the owner` / `board entry held for the owner`) counted into
/// `held_writes` and taken out of `outputs`, its other entries kept in order.
/// Only rows whose `outputs` reads as JSON and holds such an entry change.
pub(super) const MOVE_HELD_NOTES: &str = "UPDATE agent_tasks SET
         held_writes = held_writes
             + (SELECT COUNT(*) FROM json_each(outputs) o
                 WHERE json_extract(CASE o.type WHEN 'object' THEN o.value END, '$.kind')
                       IN ('message held for the owner', 'board entry held for the owner')),
         outputs = (SELECT json_group_array(CASE o.type WHEN 'object' THEN json(o.value)
                                                        WHEN 'array' THEN json(o.value)
                                                        ELSE o.value END)
                      FROM json_each(outputs) o
                     WHERE COALESCE(json_extract(CASE o.type WHEN 'object' THEN o.value END,
                                                 '$.kind'), '')
                           NOT IN ('message held for the owner', 'board entry held for the owner'))
     WHERE outputs LIKE '%held for the owner%'
       AND EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(outputs) THEN outputs ELSE '[]' END) o
                    WHERE json_extract(CASE o.type WHEN 'object' THEN o.value END, '$.kind')
                          IN ('message held for the owner', 'board entry held for the owner'));";

/// WHICH APPROVALS PUT SOMETHING TO THE OWNER (`MONTH_RUNS`, beside the
/// writes held for them — `agent_tasks.held_writes`): every one but
/// those governance decided by itself, as it recorded them — `auto`, or a
/// refusal before any policy — which it writes decided by
/// `system:governance`. One asked of the owner is written pending, with no
/// decider, and keeps whoever decided it later: the owner, its timeout
/// (`system:timeout`), or the stop that ended its task.
pub const GOVERNANCE_DECIDER: &str = "system:governance";

/// Runs that moved here after `?1` — finished, done or failed, as this node
/// saw them finish (`moved_at`, `idx_agent_tasks_moved`). `?2` as above.
/// Never a run of a task an agent made: those are a line per agent of their
/// own (daemon `own_tasks::view`), and counted there.
const RUNS_FINISHED: &str = "FROM agent_tasks INDEXED BY idx_agent_tasks_moved
     WHERE moved_at > ?1 AND status IN ('done', 'failed')
       AND (?2 OR sensitive = 0)
       AND NOT EXISTS (SELECT 1 FROM agent_todos o WHERE o.job = agent_tasks.id)";

/// Runs that moved here in the second `?1` past this node's row `?2`, done
/// or failed: a second holding more than a page is read a page at a time,
/// in row order — `idx_agent_tasks_moved` keeps a stamp's entries in that
/// order, so a page seeks from its row. `?3` as above.
const RUNS_IN_SECOND: &str = "FROM agent_tasks INDEXED BY idx_agent_tasks_moved
     WHERE moved_at = ?1 AND rowid > ?2 AND status IN ('done', 'failed')
       AND (?3 OR sensitive = 0)
       AND NOT EXISTS (SELECT 1 FROM agent_todos o WHERE o.job = agent_tasks.id)";

impl Store {
    /// An agent's stop as stored; None = never stopped.
    pub fn agent_stop(&self, agent_id: &str) -> Result<Option<AgentStop>> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT stop, stop_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(raw), at)) => Some(AgentStop::from_stored(&raw, &at.unwrap_or_default())),
            _ => None,
        })
    }

    /// An agent's stop exactly as stored, with its own stamp (`stop_at`) —
    /// what a move carries, so the receiver settles it by the same rule as
    /// the agents leg; None when it was never stopped.
    pub fn agent_stop_stored(&self, agent_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT stop, stop_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(raw), at)) => Some((raw, at.unwrap_or_default())),
            _ => None,
        })
    }

    /// Take a stop as stored on another node (`raw`, stamped `at` — a moved
    /// agent's bundle) by the same rule as the agents leg (`stop_lww`): only
    /// when it is newer than the one held here, a tie to the stop. The stamp
    /// is kept as it came, never "now" (a start the owner made after the move
    /// began must still win). One carried with a stamp this node doesn't take
    /// (`takes_stamp`) only stands in for none: it is taken where no stop is
    /// held, under the oldest stamp — read as any stored stop is, so a stop
    /// that can't be read is a stop. Whether it was taken.
    pub fn agent_stop_adopt(
        &self,
        actor: &Actor,
        agent_id: &str,
        raw: &str,
        at: &str,
    ) -> Result<bool> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a stop belongs to one agent"));
        }
        let conn = self.lock();
        governance_row_for(&conn, agent_id)?;
        let taken = match stop_lww(&conn, agent_id, raw, at)? {
            0 => conn.execute(
                "UPDATE governance SET stop = ?2, stop_at = ?3 WHERE id = ?1 AND stop IS NULL",
                rusqlite::params![agent_id, raw, super::charters::OLDEST_STAMP],
            )?,
            n => n,
        };
        if taken == 0 {
            return Ok(false);
        }
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "agent_stop_adopted",
            &format!("agent_stop_adopted:{agent_id}:{at}"),
            &json!({"id": agent_id, "stopped": AgentStop::from_stored(raw, at).stopped}),
        )?;
        Ok(true)
    }

    /// Is this agent stopped? Fails closed: a stop that can't be read, or a
    /// read that fails, is a stop.
    pub fn agent_stopped(&self, agent_id: &str) -> bool {
        let conn = self.lock();
        stopped_in(&conn, agent_id).unwrap_or(true)
    }

    /// The agents stopped now, among every governance row (a handful of
    /// rows, one per agent).
    pub fn agents_stopped(&self) -> Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT g.id FROM governance g WHERE {}",
            stopped_sql("g")
        ))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// STOP OR START AN AGENT — the owner's switch (the HTTP layer checks
    /// the owner, and the vault for a start). Stored beside its policy,
    /// clearance and charter under a stamp of its own, later than the one
    /// it replaces (`stop_at`; `updated_at` is left as it is). A stop, in
    /// the same transaction: every task of it that hasn't ended is
    /// cancelled and the approvals waiting on them denied, and its standing
    /// orders are paused — nothing of it starts past it. A start lifts the
    /// hold; its orders stay paused until the owner resumes them. The agent
    /// must be known here (configured on this node, or in the synced
    /// directory).
    pub fn agent_stop_set(
        &self,
        actor: &Actor,
        agent_id: &str,
        stopped: bool,
        why: &str,
    ) -> Result<StopOutcome> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a stop belongs to one agent"));
        }
        let known = self.agent(agent_id)?.is_some()
            || self
                .agent_directory()?
                .iter()
                .any(|(a, _, _)| a.id == agent_id);
        if !known {
            return Err(anyhow!("no such agent"));
        }
        let why: String = crate::one_line(why.trim())
            .chars()
            .take(STOP_WHY_CHARS)
            .collect();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT stop_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .filter(|p| valid_stamp(p));
        let at = super::repair::stamp_after(previous.as_deref().unwrap_or(""));
        let stop = AgentStop {
            stopped,
            why: if stopped { why } else { String::new() },
            by: actor.actor.clone(),
            at: at.clone(),
        };
        governance_row_for(&tx, agent_id)?;
        tx.execute(
            "UPDATE governance SET stop = ?2, stop_at = ?3 WHERE id = ?1",
            rusqlite::params![agent_id, stop.stored()?, at],
        )?;
        super::journal_row(&tx, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &tx,
            actor,
            if stopped {
                "agent_stopped"
            } else {
                "agent_started"
            },
            &format!(
                "agent_{}:{agent_id}:{at}",
                if stopped { "stopped" } else { "started" }
            ),
            &json!({"id": agent_id, "why": stop.why}),
        )?;
        let mut outcome = StopOutcome {
            stop,
            ..Default::default()
        };
        if stopped {
            let (cancelled, running, denied) = end_open_tasks(&tx, actor, agent_id, STOPPED_WHY)?;
            outcome.cancelled = cancelled;
            outcome.running = running;
            outcome.approvals_denied = denied;
            outcome.orders_paused =
                super::orders::pause_orders_in(&tx, actor, agent_id, "its agent was stopped")?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// THE HOST'S SIDE OF A STOP (the runner's tick, and after the agents
    /// leg applied): for a stopped agent among `agent_ids` (those this node
    /// hosts), every task that hasn't ended is cancelled — one that arrived
    /// from a node that doesn't know the stop, or that ran on before the
    /// stop reached here — and every standing order still on is paused: an
    /// order made here that the stopping node never held, or one an older
    /// node switched on since, so that starting the agent again never
    /// resumes one by itself. What it ended.
    pub fn agent_stop_enforce(&self, actor: &Actor, agent_ids: &[String]) -> Result<Enforced> {
        let stopped = self.agents_stopped()?;
        let mut out = Enforced::default();
        for agent_id in agent_ids.iter().filter(|a| stopped.contains(a)) {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            if !stopped_in(&tx, agent_id)? {
                continue;
            }
            let (c, r, _) = end_open_tasks(&tx, actor, agent_id, STOPPED_WHY)?;
            // cheap when nothing is on: one look at its orders
            let on = tx
                .query_row(
                    "SELECT 1 FROM orders WHERE agent_id = ?1 AND enabled = 1 LIMIT 1",
                    [agent_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if on {
                out.orders_paused +=
                    super::orders::pause_orders_in(&tx, actor, agent_id, "its agent was stopped")?;
            }
            tx.commit()?;
            out.cancelled.extend(c);
            out.running.extend(r);
        }
        Ok(out)
    }

    /* ————— the roster and the digest: reads through the guards ————— */

    /// One agent's tasks that haven't ended, as its roster card shows them:
    /// EVERY running one (a backlog never hides what runs), the newest
    /// `waiting_limit` proposed or queued ones, and how many of those there
    /// are in all. The ones born of a vault-open ask only with
    /// `include_sensitive` (the caller passes the viewer's vault state).
    /// Index searches on `idx_agent_tasks_agent` only.
    pub fn agent_open_tasks(
        &self,
        agent_id: &str,
        include_sensitive: bool,
        waiting_limit: usize,
    ) -> Result<AgentOpenTasks> {
        let conn = self.lock();
        let read = |sql: &str, limit: Option<usize>| -> Result<Vec<AgentTaskRow>> {
            let mut stmt = conn.prepare(sql)?;
            let rows = match limit {
                Some(n) => stmt.query_map(
                    rusqlite::params![agent_id, include_sensitive, n as i64],
                    row_to_task,
                )?,
                None => {
                    stmt.query_map(rusqlite::params![agent_id, include_sensitive], row_to_task)?
                }
            };
            rows.collect::<std::result::Result<_, _>>()
                .map_err(Into::into)
        };
        let running = read(&format!("SELECT {TASK_COLS} {RUNNING_OF_AGENT}"), None)?;
        let waiting = read(
            &format!("SELECT {TASK_COLS} {WAITING_OF_AGENT} ORDER BY created_at DESC LIMIT ?3"),
            Some(waiting_limit),
        )?;
        let waiting_total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) {WAITING_OF_AGENT}"),
            rusqlite::params![agent_id, include_sensitive],
            |r| r.get(0),
        )?;
        Ok(AgentOpenTasks {
            running,
            waiting,
            waiting_total: waiting_total.max(0) as usize,
        })
    }

    /// Every running task, of every agent (`idx_agent_tasks_status`): the
    /// digest's look for runs past their time. Running tasks are few — one
    /// per agent at a time, as the runner starts them — so none is left out.
    pub fn running_agent_tasks_all(&self, include_sensitive: bool) -> Result<Vec<AgentTaskRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!("SELECT {TASK_COLS} {RUNNING_ALL}"))?;
        let rows = stmt.query_map([include_sensitive], row_to_task)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Queued tasks that look stuck — waiting for a stated reason, or
    /// untouched since `quiet_since` — oldest first, at most `limit`, and how
    /// many there are in all (`idx_agent_tasks_status`).
    pub fn stuck_queued_tasks(
        &self,
        include_sensitive: bool,
        quiet_since: &str,
        limit: usize,
    ) -> Result<(Vec<AgentTaskRow>, usize)> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS} {STUCK_QUEUED} ORDER BY updated_at ASC LIMIT ?3"
        ))?;
        let rows: Vec<AgentTaskRow> = stmt
            .query_map(
                rusqlite::params![include_sensitive, quiet_since, limit as i64],
                row_to_task,
            )?
            .collect::<std::result::Result<_, _>>()?;
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) {STUCK_QUEUED}"),
            rusqlite::params![include_sensitive, quiet_since],
            |r| r.get(0),
        )?;
        Ok((rows, total.max(0) as usize))
    }

    /// An agent's latest report the viewer may see: the memory a finished
    /// run of it left (source `agent`, ref `task:<id>`), not replaced or
    /// retired, through the guards (a private one only with the viewer's
    /// vault open; a run born of a vault-open ask likewise). (memory id,
    /// title, when, the run's status).
    pub fn agent_last_report(
        &self,
        agent_id: &str,
        include_sensitive: bool,
    ) -> Result<Option<ReportRef>> {
        Ok(self
            .agent_reports(agent_id, include_sensitive, 1)?
            .into_iter()
            .next())
    }

    /// An agent's newest `limit` reports the viewer may see, newest first
    /// (`agent_last_report`'s rules: through the guards, a run born of a
    /// vault-open ask only with `include_sensitive`) — what Ask's `agent`
    /// handle lists (v80's roster read, a page of it).
    pub fn agent_reports(
        &self,
        agent_id: &str,
        include_sensitive: bool,
        limit: usize,
    ) -> Result<Vec<ReportRef>> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "{LAST_REPORT}{guard} ORDER BY t.finished_at DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![agent_id, include_sensitive, limit as i64],
            row_to_report,
        )?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// One run's report, if the reader may see it (`episode_guard`), and when
    /// the run started and finished: its history (daemon `agents/jobs.rs`).
    pub fn agent_task_report(&self, task_id: &str) -> Result<Option<ReportRef>> {
        let guard = self.episode_guard("e");
        report_of_task(&self.lock(), &guard, task_id)
    }

    /// WHAT A RUN'S REPORT IS NOW — its labels (area, source, Projects, whose
    /// report and under which clearance), whoever asks: a provenance read
    /// that ignores the vault, the compartments and what is switched off, so
    /// a report the reader can't see is told from one that isn't there.
    /// Decide with `flow_check` before anything the run said is shown. None:
    /// no report was ever filed; empty: it was, and it was replaced or taken
    /// away since.
    pub fn agent_task_report_labels(&self, task_id: &str) -> Result<Option<Vec<ContentLabel>>> {
        let filed: Vec<(String, bool)> = {
            let conn = self.lock();
            let mut stmt = conn.prepare(REPORTS_FILED)?;
            let rows = stmt.query_map([task_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if filed.is_empty() {
            return Ok(None);
        }
        let standing: Vec<String> = filed
            .into_iter()
            .filter(|(_, stands)| *stands)
            .map(|(id, _)| id)
            .collect();
        self.episode_labels(&standing).map(Some)
    }

    /// When a run started and when it ended (None: not yet, or not kept).
    pub fn agent_task_times(&self, task_id: &str) -> Result<(Option<String>, Option<String>)> {
        Ok(self
            .lock()
            .query_row(
                "SELECT started_at, finished_at FROM agent_tasks WHERE id = ?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    /// ONE AGENT'S RUNS THAT ENDED IN `[from, to)` — its roster card's
    /// month (`MONTH_RUNS`): how many, how each ended, and how many the
    /// owner was asked about. One statement, a seek to the span on the
    /// agent's index — never its earlier history. The tasks born of a
    /// vault-open ask only with `include_sensitive`.
    pub fn agent_month_runs(
        &self,
        agent_id: &str,
        from: &str,
        to: &str,
        include_sensitive: bool,
    ) -> Result<MonthRuns> {
        let conn = self.lock();
        let n = |r: &rusqlite::Row, i: usize| -> rusqlite::Result<usize> {
            Ok(r.get::<_, i64>(i)?.max(0) as usize)
        };
        Ok(conn.query_row(
            MONTH_RUNS,
            rusqlite::params![agent_id, from, to, include_sensitive, STOPPED_WHY],
            |r| {
                Ok(MonthRuns {
                    runs: n(r, 0)?,
                    ok: n(r, 1)?,
                    failed: n(r, 2)?,
                    cancelled: n(r, 3)?,
                    stopped: n(r, 4)?,
                    refused: n(r, 5)?,
                    needed_approval: n(r, 6)?,
                })
            },
        )?)
    }

    /// How many messages this sender (`agent:<id>`) has waiting for the
    /// owner's OK — every one, not a page (`idx_agent_messages_status`).
    pub fn messages_held_from(&self, sender: &str) -> Result<usize> {
        let conn = self.lock();
        let n: i64 = conn.query_row(HELD_FROM, [sender], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// How many messages sent to this agent it hasn't read (its inbox).
    pub fn agent_unread_count(&self, agent_id: &str) -> Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row(UNREAD_OF, [agent_id], |r| r.get(0))?)
    }

    /// Cancel one task: it ends, and the approvals waiting on it are denied,
    /// in one transaction. One already cancelled stays so; one that ended
    /// another way is an error.
    pub fn cancel_agent_task(&self, actor: &Actor, id: &str, why: &str) -> Result<AgentTaskRow> {
        let task = self
            .agent_task(id)?
            .ok_or_else(|| anyhow!("no such task"))?;
        if task.status == "cancelled" {
            return Ok(task);
        }
        let ended = {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            let ended = end_open_task(&tx, actor, id, &task.updated_at, why)?;
            tx.commit()?;
            ended
        };
        let now = self
            .agent_task(id)?
            .ok_or_else(|| anyhow!("task vanished after write"))?;
        if ended.is_none() {
            return Err(anyhow!("that task already ended ({})", now.status));
        }
        Ok(now)
    }

    /// The runs that moved here after `after` (finished, done or failed, as
    /// this node saw them finish — `MOVED_AT_DDL`), OLDEST first — the
    /// digest pages forward from the owner's last look, so a page never
    /// skips what came before it — each with when it moved here, when it
    /// finished, and its report as the viewer may see it (None: not here
    /// yet, or private while the viewer's vault is locked). Runs born of a
    /// vault-open ask only with `include_sensitive`.
    pub fn agent_runs_finished(
        &self,
        after: &str,
        include_sensitive: bool,
        limit: usize,
    ) -> Result<Vec<FinishedRun>> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS}, moved_at AS moved, finished_at AS finished {RUNS_FINISHED}
             ORDER BY moved_at ASC LIMIT ?3"
        ))?;
        let tasks: Vec<(AgentTaskRow, String, Option<String>)> = stmt
            .query_map(
                rusqlite::params![after, include_sensitive, limit as i64],
                |r| Ok((row_to_task(r)?, r.get("moved")?, r.get("finished")?)),
            )?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::new();
        for (task, moved_at, finished_at) in tasks {
            let report = report_of_task(&conn, &guard, &task.id)?;
            out.push(FinishedRun {
                task,
                moved_at,
                finished_at,
                report,
            });
        }
        Ok(out)
    }

    /// How many runs moved here after `after` (done or failed) — every one
    /// the viewer may see, not just a page (`idx_agent_tasks_moved`).
    pub fn agent_runs_finished_count(&self, after: &str, include_sensitive: bool) -> Result<usize> {
        let conn = self.lock();
        let n: i64 = conn.query_row(
            &format!("SELECT COUNT(*) {RUNS_FINISHED}"),
            rusqlite::params![after, include_sensitive],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    /// The runs that moved here in the second `at` past this node's row
    /// `after_row` (0: from the first), done or failed, in row order, at
    /// most `limit` — a second holding more than a page of the digest is
    /// read a page at a time, never whole — each with its row
    /// (`agent_runs_finished`'s rules).
    pub fn agent_runs_finished_in_second(
        &self,
        at: &str,
        after_row: i64,
        include_sensitive: bool,
        limit: usize,
    ) -> Result<Vec<(i64, FinishedRun)>> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS}, rowid AS row_seq, finished_at AS finished {RUNS_IN_SECOND}
             ORDER BY rowid LIMIT ?4"
        ))?;
        let tasks: Vec<(i64, AgentTaskRow, Option<String>)> = stmt
            .query_map(
                rusqlite::params![at, after_row, include_sensitive, limit as i64],
                |r| Ok((r.get("row_seq")?, row_to_task(r)?, r.get("finished")?)),
            )?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::new();
        for (row, task, finished_at) in tasks {
            let report = report_of_task(&conn, &guard, &task.id)?;
            out.push((
                row,
                FinishedRun {
                    task,
                    moved_at: at.to_string(),
                    finished_at,
                    report,
                },
            ));
        }
        Ok(out)
    }

    /// How many runs moved here in the second `at` past the row `after_row`
    /// (done or failed) — every one the viewer may see.
    pub fn agent_runs_finished_in_second_count(
        &self,
        at: &str,
        after_row: i64,
        include_sensitive: bool,
    ) -> Result<usize> {
        let conn = self.lock();
        let n: i64 = conn.query_row(
            &format!("SELECT COUNT(*) {RUNS_IN_SECOND}"),
            rusqlite::params![at, after_row, include_sensitive],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    /// The threads settled after `after`, OLDEST first, as
    /// `agent_runs_finished` pages: (thread, when, its parties' names, its
    /// summary memory as the viewer may see it) — each at its latest
    /// settling message (`SETTLED_LATEST`). A thread whose summary is
    /// private is left out while the viewer's vault is locked — the whole
    /// line, never "one hidden" — by the statement itself, before its
    /// limit: the `limit` read are all in view, so a run of hidden ones
    /// never stands in for a page. With them, when `limit` threads were
    /// read, the time of the last one: past it, not every thread was read.
    pub fn threads_settled(
        &self,
        after: &str,
        limit: usize,
    ) -> Result<(Vec<SettledThread>, Option<String>)> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let mut stmt = conn.prepare(&settled_between_sql(&guard))?;
        let rows: Vec<SettledThread> = stmt
            .query_map(rusqlite::params![after, limit as i64], row_to_settled)?
            .collect::<std::result::Result<_, _>>()?;
        let read_to = (rows.len() >= limit)
            .then(|| rows.last().map(|t| t.at.clone()))
            .flatten();
        Ok((summaries_in_view(&conn, &guard, rows)?, read_to))
    }

    /// How many threads settled after `after` that the viewer may see — the
    /// rule `threads_settled` shows them by (a thread whose summary isn't
    /// in view is left out, and not counted).
    pub fn threads_settled_count(&self, after: &str) -> Result<usize> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let n: i64 = conn.query_row(&settled_count_sql(&guard), [after], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// The threads settled in the second `at` whose name sorts past
    /// `after_thread` ("": from the first), by name, at most `limit` — a
    /// second holding more than a page of the digest is read a page at a
    /// time, never whole — only those the viewer may see
    /// (`threads_settled`'s rules: a thread settled again after `at` stands
    /// after it, not in it).
    pub fn threads_settled_in_second(
        &self,
        at: &str,
        after_thread: &str,
        limit: usize,
    ) -> Result<Vec<SettledThread>> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let mut stmt = conn.prepare(&settled_in_second_sql(&guard))?;
        let rows: Vec<SettledThread> = stmt
            .query_map(
                rusqlite::params![at, after_thread, limit as i64],
                row_to_settled,
            )?
            .collect::<std::result::Result<_, _>>()?;
        summaries_in_view(&conn, &guard, rows)
    }

    /// How many threads settled in the second `at` past `after_thread`
    /// that the viewer may see.
    pub fn threads_settled_in_second_count(&self, at: &str, after_thread: &str) -> Result<usize> {
        let guard = self.episode_guard("e");
        let conn = self.lock();
        let n: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM ({})", settled_in_second_sql(&guard)),
            rusqlite::params![at, after_thread, -1i64],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    /// Messages held for the owner's OK, newest first.
    pub fn messages_held(&self, limit: usize) -> Result<Vec<super::MessageRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLS} FROM agent_messages {HELD_MESSAGES}"
        ))?;
        let rows = stmt.query_map([limit as i64], row_to_message)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// How many messages are held for the owner's OK, in all.
    pub fn messages_held_count(&self) -> Result<usize> {
        let conn = self.lock();
        let n: i64 = conn.query_row(HELD_COUNT, [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// What waits for the owner on the boards the viewer may see (a vaulted
    /// board only with the viewer's vault open): entries held for the
    /// owner's OK, and posts proposed and not yet marked — a page of at most
    /// `limit`, oldest first, after the cursor `after` (None: from the
    /// first). (board, entry) pairs, and the cursor of the next page when
    /// this one was full (None: nothing follows), so a caller that leaves
    /// some out as it reads can go on past them.
    ///
    /// The page is read whole by its one statement (each entry's own
    /// columns), and the boards it is on by one more — never a read per
    /// entry, however many a page holds.
    pub fn board_entries_waiting(
        &self,
        after: Option<&EntriesCursor>,
        limit: usize,
    ) -> Result<WaitingEntries> {
        let guard = self.scope_guard("n.scope");
        let (from_at, from_id) = after.map_or(("", ""), |c| (c.0.as_str(), c.1.as_str()));
        let conn = self.lock();
        let rows: Vec<super::BoardEntryRow> = {
            let mut stmt = conn.prepare(&entries_waiting_sql(&guard))?;
            let rows = stmt.query_map(
                rusqlite::params![limit as i64, from_at, from_id],
                super::coordination::row_to_entry,
            )?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let next = (rows.len() >= limit)
            .then(|| {
                rows.last()
                    .map(|e| EntriesCursor(e.created_at.clone(), e.id.clone()))
            })
            .flatten();
        // the boards they are on (a handful), by one read
        let ids: Vec<&str> = rows
            .iter()
            .map(|e| e.board_id.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut boards: std::collections::HashMap<String, super::BoardRow> =
            std::collections::HashMap::new();
        for chunk in ids.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM notes_index WHERE kind = 'board' AND id IN ({marks})",
                super::coordination::BOARD_COLS
            ))?;
            for board in stmt.query_map(
                rusqlite::params_from_iter(chunk.iter()),
                super::coordination::row_to_board,
            )? {
                let board = board?;
                boards.insert(board.id.clone(), board);
            }
        }
        let entries = rows
            .into_iter()
            .filter_map(|e| boards.get(&e.board_id).cloned().map(|b| (b, e)))
            .collect();
        Ok(WaitingEntries { entries, next })
    }

    /// How many board entries wait for the owner on the boards the viewer
    /// may see — every one, by one count (`board_entries_waiting`'s
    /// entries, none left out: what a locked viewer's digest may show of
    /// them is decided entry by entry, so it counts as it pages instead).
    pub fn board_entries_waiting_count(&self) -> Result<usize> {
        let guard = self.scope_guard("n.scope");
        let conn = self.lock();
        let n: i64 = conn.query_row(&entries_waiting_count_sql(&guard), [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }
}

/// A memory a run or a thread left, as the viewer may see it.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ReportRef {
    pub episode_id: String,
    pub title: String,
    pub at: Option<String>,
    /// The run's status (done | failed); `done` for a thread's summary.
    pub status: String,
    /// The run it is of, and what was asked ("" for a thread's summary).
    pub task: String,
    pub asked: String,
}

fn row_to_report(r: &rusqlite::Row) -> rusqlite::Result<ReportRef> {
    Ok(ReportRef {
        episode_id: r.get(0)?,
        title: r.get(1)?,
        at: r.get(2)?,
        status: r.get(3)?,
        task: r.get(4)?,
        asked: r.get(5)?,
    })
}

/// One run's report as the viewer may see it (`guard`: the episode guard on
/// `e`), on the episodes' unique index.
fn report_of_task(
    conn: &rusqlite::Connection,
    guard: &str,
    task_id: &str,
) -> Result<Option<ReportRef>> {
    conn.query_row(
        &format!("{REPORT_OF_TASK}{guard}"),
        [task_id],
        row_to_report,
    )
    .optional()
    .map_err(Into::into)
}

/// A settled thread as `settled_sql` reads it.
fn row_to_settled(r: &rusqlite::Row) -> rusqlite::Result<SettledThread> {
    Ok(SettledThread {
        thread: r.get(0)?,
        at: r.get(1)?,
        between: vec![r.get(2)?, r.get(3)?],
        summary: r.get::<_, Option<String>>(4)?.map(|id| ReportRef {
            episode_id: id,
            ..Default::default()
        }),
        sent_at: r.get(5)?,
    })
}

/// A run that moved here (`agent_runs_finished`).
#[derive(Debug, Clone)]
pub struct FinishedRun {
    pub task: AgentTaskRow,
    /// When this node saw it finish (`moved_at`): what the digest pages by.
    pub moved_at: String,
    /// When it finished, as the node that ran it stamped it.
    pub finished_at: Option<String>,
    /// Its report as the viewer may see it.
    pub report: Option<ReportRef>,
}

/// The threads read, each with its summary as the viewer may see it — one
/// whose summary went into the vault since the statement read it, with
/// this viewer's shut, left out.
fn summaries_in_view(
    conn: &rusqlite::Connection,
    guard: &str,
    rows: Vec<SettledThread>,
) -> Result<Vec<SettledThread>> {
    let mut out = Vec::new();
    for mut thread in rows {
        if let Some(summary) = &thread.summary {
            let seen = conn
                .query_row(
                    &format!(
                        "SELECT e.id, e.title, e.event_time, 'done', '', '' FROM episodes e
                         WHERE e.id = ?1 AND e.superseded_by IS NULL{guard}"
                    ),
                    [&summary.episode_id],
                    row_to_report,
                )
                .optional()?;
            match seen {
                Some(seen) => thread.summary = Some(seen),
                None => continue,
            }
        }
        out.push(thread);
    }
    Ok(out)
}

/// One agent's runs that ended in a span, as its roster card counts them
/// (`agent_month_runs`).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct MonthRuns {
    /// Every run that ended: ok, failed, cancelled (stopped ones included)
    /// or refused.
    pub runs: usize,
    /// Finished, done.
    pub ok: usize,
    pub failed: usize,
    /// Cancelled — by the owner, declined before it started, by a pause of
    /// its order, or by its agent's stop.
    pub cancelled: usize,
    /// Of the cancelled, those its agent's stop ended (`STOPPED_WHY`).
    pub stopped: usize,
    /// Never sent: refused by its policy (`never`), or its agent was stopped.
    pub refused: usize,
    /// Of all of them, those the owner was asked about — their start or any
    /// action (an approval not decided by `GOVERNANCE_DECIDER`).
    pub needed_approval: usize,
}

/// One agent's tasks that haven't ended, as its card shows them.
#[derive(Debug, Clone, Default)]
pub struct AgentOpenTasks {
    /// Every running task.
    pub running: Vec<AgentTaskRow>,
    /// The newest proposed or queued ones (a page).
    pub waiting: Vec<AgentTaskRow>,
    /// How many proposed or queued ones there are in all.
    pub waiting_total: usize,
}

/// Where a page of waiting board entries ends: (created_at, entry id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntriesCursor(pub String, pub String);

/// A page of the board entries waiting for the owner.
#[derive(Debug, Clone, Default)]
pub struct WaitingEntries {
    pub entries: Vec<(super::BoardRow, super::BoardEntryRow)>,
    /// Where the next page starts; None when this one wasn't full.
    pub next: Option<EntriesCursor>,
}

/// A thread an agent's message settled.
#[derive(Debug, Clone, Serialize)]
pub struct SettledThread {
    pub thread: String,
    /// When this node saw its latest settling message (`moved_at`): what
    /// the digest pages by.
    pub at: String,
    pub between: Vec<String>,
    /// Its summary as it stands now (a thread settled again: the latest
    /// revision), as the viewer may see it.
    pub summary: Option<ReportRef>,
    /// When that message was sent, as its sender stamped it.
    pub sent_at: String,
}

/// An agent's finished runs, newest first (`idx_agent_tasks_agent`), with
/// the report each left (by its ref, on the episodes' unique index). The
/// caller adds the episode guard and the order. `?1` agent, `?2` include
/// runs born of a vault-open ask.
const LAST_REPORT: &str = "SELECT e.id, e.title, e.event_time, t.status, t.id, t.request
     FROM agent_tasks t
     JOIN episodes e ON e.source = 'agent' AND e.source_ref = 'task:' || t.id
     WHERE t.agent_id = ?1 AND t.finished_at IS NOT NULL AND (?2 OR t.sensitive = 0)
       AND e.superseded_by IS NULL";

/// One run's report (the caller adds the guard). `?1` task.
const REPORT_OF_TASK: &str = "SELECT e.id, e.title, e.event_time, t.status, t.id, t.request
     FROM agent_tasks t
     JOIN episodes e ON e.source = 'agent' AND e.source_ref = 'task:' || t.id
     WHERE t.id = ?1 AND e.superseded_by IS NULL";

/// Every report filed for one run, and whether it stands. `?1` task.
const REPORTS_FILED: &str = "SELECT e.id, e.superseded_by IS NULL
     FROM episodes e /* all-episodes: labels only, to decide what may be shown */
     WHERE e.source = 'agent' AND e.source_ref = 'task:' || ?1";

/// Messages held for the owner's OK, newest first (`idx_agent_messages_status`),
/// after the caller's `SELECT … FROM agent_messages`. `?1` the limit.
const HELD_MESSAGES: &str = "WHERE status = 'held' ORDER BY sent_at DESC, id DESC LIMIT ?1";

/// How many messages are held (`idx_agent_messages_status`).
const HELD_COUNT: &str = "SELECT COUNT(*) FROM agent_messages WHERE status = 'held'";

/// How many messages one sender has held (`idx_agent_messages_status`).
/// `?1` the sender.
const HELD_FROM: &str = "SELECT COUNT(*) FROM agent_messages WHERE status = 'held' AND sender = ?1";

/// An agent's unread messages (`idx_agent_messages_status`). `?1` agent.
const UNREAD_OF: &str = "SELECT COUNT(*) FROM agent_messages
     WHERE status = 'sent' AND recipient = ?1 AND read_at IS NULL";

/// A SETTLED THREAD STANDS AT ITS LATEST SETTLING MESSAGE AS THIS NODE SAW
/// THEM: each settling message `m` (`idx_agent_messages_settled`, whose
/// condition this repeats word for word) that no settling message of its
/// thread follows (by when it moved here — `moved_at` —, then id —
/// `idx_agent_messages_thread`), with its two parties, when it was sent,
/// and the thread's summary AS IT STANDS: of the summaries its settling
/// messages name, the one not replaced (a thread settled again is filed
/// again under `#r<n>`, which replaces the earlier summary — and the
/// earlier settling messages keep naming that one), never the greatest id,
/// which is a hash; with none standing (each replaced or retired, or the
/// one that replaces them not here yet), one it names, which the reads
/// then find out of view. So a thread settled more than once is one
/// thread, in one second, whichever span a read or a count takes: never in
/// a second and after it too. The caller adds the span on `m` (`AND …`).
const SETTLED_LATEST: &str =
    "SELECT m.thread, m.moved_at AS at, m.sender_name AS a, m.recipient_name AS b,
            COALESCE(
              (SELECT MAX(s.summary_episode)
                 FROM agent_messages s INDEXED BY idx_agent_messages_thread
                 JOIN episodes se ON se.id = s.summary_episode
                WHERE s.thread = m.thread AND s.settles = 1 AND s.status = 'sent'
                  AND se.superseded_by IS NULL),
              (SELECT MAX(s.summary_episode)
                 FROM agent_messages s INDEXED BY idx_agent_messages_thread
                WHERE s.thread = m.thread AND s.settles = 1 AND s.status = 'sent')) AS summary,
            m.sent_at AS sent
     FROM agent_messages m INDEXED BY idx_agent_messages_settled
     WHERE m.settles = 1 AND m.status = 'sent'
       AND NOT EXISTS (SELECT 1 FROM agent_messages l INDEXED BY idx_agent_messages_thread
                       WHERE l.thread = m.thread AND l.settles = 1 AND l.status = 'sent'
                         AND (l.moved_at, l.id) > (m.moved_at, m.id))";

/// The threads of `SETTLED_LATEST` in `span` that the viewer may see (a
/// summary filed must be in view — `guard`: the episode guard on `e`),
/// then `tail` (order and limit). Read in the index's order, a page stops
/// once it holds its limit in view: it walks the page, the threads out of
/// view and the earlier settlements of threads settled again later —
/// never the rest of the backlog.
fn settled_sql(span: &str, guard: &str, tail: &str) -> String {
    format!(
        "SELECT settled.thread, settled.at, settled.a, settled.b, settled.summary, settled.sent
         FROM ({SETTLED_LATEST} AND {span}) settled
         WHERE settled.summary IS NULL
            OR EXISTS (SELECT 1 FROM episodes e
                       WHERE e.id = settled.summary AND e.superseded_by IS NULL{guard})
         {tail}"
    )
}

/// The threads whose latest settling message moved here after `?1`, oldest
/// first, at most `?2` (`settled_sql`'s rules).
fn settled_between_sql(guard: &str) -> String {
    settled_sql(
        "m.moved_at > ?1",
        guard,
        "ORDER BY settled.at, settled.thread LIMIT ?2",
    )
}

/// The threads whose latest settling message moved here in the second
/// `?1`, with names past `?2`, by name, at most `?3` (-1: all)
/// (`settled_sql`'s rules).
fn settled_in_second_sql(guard: &str) -> String {
    settled_sql(
        "m.moved_at = ?1 AND m.thread > ?2",
        guard,
        "ORDER BY settled.thread LIMIT ?3",
    )
}

/// How many threads settled after `?1` show to the viewer —
/// `settled_between_sql`'s threads, every one.
fn settled_count_sql(guard: &str) -> String {
    format!(
        "SELECT COUNT(*) FROM ({})",
        settled_sql("m.moved_at > ?1", guard, "")
    )
}

/// Board entries waiting for the owner: held ones, and proposed posts not
/// yet marked, on boards that aren't deleted — read by
/// `idx_board_entries_waiting`, whose condition the first term repeats
/// word for word, in its (created_at, id) order. The caller puts what it
/// selects before it and adds the guard on the board's note, then
/// `entries_waiting_sql` the cursor and the limit.
const ENTRIES_WAITING: &str = "FROM board_entries b INDEXED BY idx_board_entries_waiting
     JOIN notes_index n ON n.id = b.board_id
     WHERE (b.status = 'held'
            OR (b.status = 'live' AND b.kind = 'proposal' AND b.outcome IS NULL))
       AND n.kind = 'board' AND n.status != 'deleted'";

/// A page of `ENTRIES_WAITING` (`guard`: the scope guard on `n.scope`), each
/// entry's own columns: at most `?1`, past the cursor (`?2` created_at, `?3`
/// id) — a seek on the index from the cursor, never a read of every waiting
/// entry again.
fn entries_waiting_sql(guard: &str) -> String {
    let cols = super::coordination::ENTRY_COLS
        .split(',')
        .map(|c| format!("b.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT {cols} {ENTRIES_WAITING}{guard} AND (b.created_at, b.id) > (?2, ?3)
         ORDER BY b.created_at, b.id LIMIT ?1"
    )
}

/// How many `ENTRIES_WAITING` there are (`guard` as above).
fn entries_waiting_count_sql(guard: &str) -> String {
    format!("SELECT COUNT(*) {ENTRIES_WAITING}{guard}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_stop_reads_stopped_unless_it_says_otherwise() {
        assert!(!AgentStop::from_stored(r#"{"stopped":false}"#, "").stopped);
        for raw in [
            r#"{"stopped":true}"#,
            r#"{"stopped":"no"}"#,
            r#"{"stopped":0}"#,
            r#"{}"#,
            "[]",
            "not json",
            "",
        ] {
            assert!(AgentStop::from_stored(raw, "").stopped, "{raw:?}");
        }
        // the SQL twin agrees, row by row
        let s = Store::open_in_memory().unwrap();
        let conn = s.lock();
        for (raw, stopped) in [
            (r#"{"stopped":false}"#, false),
            (r#"{"stopped":true}"#, true),
            (r#"{"stopped":"no"}"#, true),
            (r#"{"stopped":0}"#, true),
            (r#"{}"#, true),
            ("[]", true),
            ("not json", true),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO governance (id, policy, updated_at, stop, stop_at)
                 VALUES ('ag_x', '{}', '2026-01-01T00:00:00Z', ?1, '2026-01-01T00:00:00Z')",
                [raw],
            )
            .unwrap();
            assert_eq!(stopped_in(&conn, "ag_x").unwrap(), stopped, "{raw:?}");
            assert_eq!(AgentStop::from_stored(raw, "").stopped, stopped, "{raw:?}");
        }
    }

    #[test]
    fn test_order_stands_carries_the_stop_condition() {
        let stands: String = super::super::orders::ORDER_STANDS
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let stopped: String = stopped_sql("g")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(stands.contains(&stopped), "{stands}");
    }

    #[test]
    fn test_a_tie_goes_to_the_stop() {
        let stop = r#"{"stopped":true,"why":"","by":"human:a"}"#;
        let start = r#"{"stopped":false,"why":"","by":"human:z"}"#;
        assert!(tie_wins(stop, start));
        assert!(!tie_wins(start, stop));
        let s = Store::open_in_memory().unwrap();
        let conn = s.lock();
        conn.execute(
            "INSERT INTO governance (id, policy, updated_at, stop, stop_at)
             VALUES ('ag_x', '{}', '2026-01-01T00:00:00Z', ?1, '2026-01-02T00:00:00Z')",
            [stop],
        )
        .unwrap();
        // the start in the same second loses; a later one wins; an older
        // one, or one a node doesn't take, changes nothing
        assert_eq!(
            stop_lww(&conn, "ag_x", start, "2026-01-02T00:00:00Z").unwrap(),
            0
        );
        assert_eq!(
            stop_lww(&conn, "ag_x", start, "2026-01-01T00:00:00Z").unwrap(),
            0
        );
        assert_eq!(
            stop_lww(&conn, "ag_x", start, "9999-12-31T23:59:59Z").unwrap(),
            0
        );
        assert_eq!(stop_lww(&conn, "ag_x", start, "zzzz").unwrap(), 0);
        assert_eq!(
            stop_lww(&conn, "ag_x", start, "2026-01-03T00:00:00Z").unwrap(),
            1
        );
        assert!(!stopped_in(&conn, "ag_x").unwrap());
        // and a stop in the same second as that start wins
        assert_eq!(
            stop_lww(&conn, "ag_x", stop, "2026-01-03T00:00:00Z").unwrap(),
            1
        );
        assert!(stopped_in(&conn, "ag_x").unwrap());
    }

    /// WHAT A STOP ENDS REACHES EVERY NODE: each cancellation and denial is
    /// stamped past its row's own stamp, so a peer holding the task and its
    /// approval at a stamp of this second — or one ahead of this node's
    /// clock — takes them (the agents leg applies a row only when strictly
    /// newer), and never keeps the task open or the approval pending.
    #[test]
    fn test_what_a_stop_ends_outranks_the_rows_it_ends() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:test");
        let agent = a
            .save_agent(
                &owner,
                None,
                &super::super::AgentIn {
                    name: "stopped-agent".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: Some(true),
                },
            )
            .unwrap();
        let task = a
            .create_agent_task(&owner, None, Some(&agent.id), "r", "b", &[], None, false)
            .unwrap();
        let approval = a
            .add_approval(&task.id, "dispatch", None, "s", &json!({}), "pending", None)
            .unwrap();
        // their last write, as the peer holds it: stamped ahead of this
        // node's clock (a write in this same second, or a clock ahead)
        let ahead = (chrono::Utc::now() + chrono::Duration::seconds(30))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        for table in ["agent_tasks", "agent_approvals"] {
            a.lock()
                .execute(&format!("UPDATE {table} SET updated_at = ?1"), [&ahead])
                .unwrap();
        }
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let stopped = a.agent_stop_set(&owner, &agent.id, true, "enough").unwrap();
        assert_eq!(stopped.cancelled, vec![task.id.clone()]);
        assert_eq!(stopped.approvals_denied, 1);
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_task(&task.id).unwrap().unwrap().status, "cancelled");
        assert_eq!(b.approval(&approval).unwrap().unwrap()["status"], "denied");
    }

    /// Every supervision read is narrowed by an index — never a scan of the
    /// tasks, messages, board entries or memories, for each agent or once.
    #[test]
    fn test_the_supervision_reads_search_indexes() {
        let s = Store::open_in_memory().unwrap();
        let conn = s.lock();
        let guard = " AND e.scope != 'private'";
        let board_guard = " AND n.scope != 'private'";
        let cases: Vec<(String, &[&str])> = vec![
            (
                format!("{LAST_REPORT}{guard} ORDER BY t.finished_at DESC LIMIT ?3"),
                &["agent_tasks", "episodes"],
            ),
            (HELD_FROM.to_string(), &["agent_messages"]),
            (
                format!("{REPORT_OF_TASK}{guard}"),
                &["agent_tasks", "episodes"],
            ),
            (REPORTS_FILED.to_string(), &["episodes"]),
            (UNREAD_OF.to_string(), &["agent_messages"]),
            (
                format!("SELECT {MESSAGE_COLS} FROM agent_messages {HELD_MESSAGES}"),
                &["agent_messages"],
            ),
            (HELD_COUNT.to_string(), &["agent_messages"]),
            (settled_between_sql(guard), &["agent_messages", "episodes"]),
            (settled_count_sql(guard), &["agent_messages", "episodes"]),
            (
                entries_waiting_sql(board_guard),
                &["board_entries", "notes_index"],
            ),
            (
                settled_in_second_sql(guard),
                &["agent_messages", "episodes"],
            ),
            (
                format!("SELECT COUNT(*) FROM ({})", settled_in_second_sql(guard)),
                &["agent_messages", "episodes"],
            ),
            (
                format!(
                    "SELECT {TASK_COLS}, rowid AS row_seq, finished_at AS finished \
                     {RUNS_IN_SECOND} ORDER BY rowid LIMIT ?4"
                ),
                &["agent_tasks"],
            ),
            (
                format!("SELECT COUNT(*) {RUNS_IN_SECOND}"),
                &["agent_tasks"],
            ),
            (OPEN_TASKS_OF_AGENT.to_string(), &["agent_tasks"]),
            (
                format!("SELECT {TASK_COLS} {RUNNING_OF_AGENT}"),
                &["agent_tasks"],
            ),
            (
                format!("SELECT {TASK_COLS} {WAITING_OF_AGENT} ORDER BY created_at DESC LIMIT ?3"),
                &["agent_tasks"],
            ),
            (
                format!("SELECT COUNT(*) {WAITING_OF_AGENT}"),
                &["agent_tasks"],
            ),
            (
                format!("SELECT {TASK_COLS} {RUNNING_ALL}"),
                &["agent_tasks"],
            ),
            (
                format!("SELECT {TASK_COLS} {STUCK_QUEUED} ORDER BY updated_at ASC LIMIT ?3"),
                &["agent_tasks"],
            ),
            (format!("SELECT COUNT(*) {STUCK_QUEUED}"), &["agent_tasks"]),
            (
                format!(
                    "SELECT {TASK_COLS}, moved_at AS moved, finished_at AS finished \
                     {RUNS_FINISHED} ORDER BY moved_at ASC LIMIT ?3"
                ),
                &["agent_tasks"],
            ),
            (format!("SELECT COUNT(*) {RUNS_FINISHED}"), &["agent_tasks"]),
            (
                super::super::charters::AGENT_USAGE_SQL.to_string(),
                &["agent_tasks", "llm_usage"],
            ),
            (MONTH_RUNS.to_string(), &["agent_tasks", "agent_approvals"]),
            (
                super::super::agents::approvals_by_agent_sql(" AND COALESCE(t.sensitive, 0) = 0"),
                &["agent_approvals", "agent_tasks"],
            ),
            (
                super::super::agents::pending_counts_of_agent_sql(
                    " AND COALESCE(t.sensitive, 0) = 0",
                ),
                &["agent_approvals", "agent_tasks"],
            ),
        ];
        let plan_of = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let args = vec!["x"; stmt.parameter_count()];
            stmt.query_map(rusqlite::params_from_iter(args), |r| r.get(3))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap()
        };
        for (sql, tables) in cases {
            let plan = plan_of(&sql);
            // every table read is a SEARCH on an index — never a SCAN of
            // any of them (aliases name them in the plan: `SCAN t`); only
            // the threads grouped from the index (`settled`, or a count's
            // subquery), the approvals ranked from theirs (`ranked`) — rows
            // made by the statement itself — and one run's own `outputs`
            // (`wrote`, at most 200 entries of the row in hand) or its brief's
            // labels (`label`, at most `MAX_BRIEF_LABELS`) are read in turn
            assert!(
                plan.iter().all(|step| !step.starts_with("SCAN")
                    || step == "SCAN settled"
                    || step == "SCAN ranked"
                    || step.starts_with("SCAN wrote VIRTUAL TABLE")
                    || step.starts_with("SCAN label VIRTUAL TABLE")
                    || step.starts_with("SCAN (subquery-")),
                "a table of {tables:?} is scanned:\n{sql}\n{plan:?}"
            );
            let searched = plan.iter().filter(|s| s.starts_with("SEARCH")).count();
            assert!(searched >= tables.len(), "{sql}\n{plan:?}");
        }
        // counting every waiting entry walks the partial index that holds
        // the waiting entries and nothing else, each board by its key —
        // never the entries table
        let plan = plan_of(&entries_waiting_count_sql(board_guard));
        assert!(
            plan.iter().all(|step| step.starts_with("SEARCH n ")
                || step.starts_with("SCAN b USING INDEX idx_board_entries_waiting")
                || step.starts_with("SCAN b USING COVERING INDEX idx_board_entries_waiting")),
            "{plan:?}"
        );
        // the pages the digest reads on — waiting entries past a cursor, the
        // threads settled after a mark, a crowded second's runs and threads
        // past a row or a name — come in their index's order: nothing is
        // gathered and sorted first, so a page stops once it is full
        for sql in [
            entries_waiting_sql(board_guard),
            settled_between_sql(guard),
            settled_in_second_sql(guard),
            format!(
                "SELECT {TASK_COLS}, rowid AS row_seq, finished_at AS finished \
                 {RUNS_IN_SECOND} ORDER BY rowid LIMIT ?4"
            ),
            format!(
                "SELECT {TASK_COLS}, moved_at AS moved, finished_at AS finished \
                 {RUNS_FINISHED} ORDER BY moved_at ASC LIMIT ?3"
            ),
        ] {
            let plan = plan_of(&sql);
            assert!(
                plan.iter().all(|step| !step.contains("TEMP B-TREE")),
                "a page is sorted before its limit:\n{sql}\n{plan:?}"
            );
        }
    }

    /// WHAT AN EARLIER BUILD NOTED OF HELD WRITES MOVES INTO THE COUNT (v81):
    /// a task whose `outputs` holds notes of a message and a board entry held
    /// for the owner gets them counted in `held_writes` and taken out of what
    /// it wrote, its other outputs kept in order; one whose `outputs` doesn't
    /// read is left as it is; no relay stamp moves (nothing is sent again).
    #[test]
    fn test_held_notes_an_earlier_build_kept_in_outputs_move_into_the_count() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("h.db");
        {
            let s = Store::open(&path).unwrap();
            let conn = s.lock();
            let task = |id: &str, outputs: &str| {
                conn.execute(
                    "INSERT INTO agent_tasks (id, agent_id, request, brief, status, outputs,
                                              created_at, updated_at)
                     VALUES (?1, 'ag_x', 'r', 'b', 'done', ?2, '2026-11-02T00:00:00Z',
                             '2026-11-02T00:00:00Z')",
                    rusqlite::params![id, outputs],
                )
                .unwrap();
            };
            task(
                "at_noted",
                r#"[{"kind":"proposal","id":"pr_1","at":"t1"},
                    {"kind":"message held for the owner","id":"am_1","at":"t2"},
                    {"kind":"note","id":"nt_1","at":"t3"},
                    {"kind":"board entry held for the owner","id":"be_1","at":"t4"}]"#,
            );
            task("at_unreadable", "held for the owner, not JSON");
            task("at_plain", r#"[{"kind":"note","id":"nt_2","at":"t5"}]"#);
            // a file from before the count
            conn.execute_batch(
                "ALTER TABLE agent_tasks DROP COLUMN held_writes;
                 PRAGMA user_version = 80;",
            )
            .unwrap();
        }
        let relay = |conn: &rusqlite::Connection| -> Vec<String> {
            let mut stmt = conn
                .prepare("SELECT synced_at FROM agent_tasks ORDER BY id")
                .unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        let before = relay(&rusqlite::Connection::open(&path).unwrap());
        let s = Store::open(&path).unwrap();
        let conn = s.lock();
        let row = |id: &str| -> (i64, String) {
            conn.query_row(
                "SELECT held_writes, outputs FROM agent_tasks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let (held, outputs) = row("at_noted");
        assert_eq!(held, 2);
        let outputs: serde_json::Value = serde_json::from_str(&outputs).unwrap();
        assert_eq!(
            outputs,
            json!([{"kind": "proposal", "id": "pr_1", "at": "t1"},
                   {"kind": "note", "id": "nt_1", "at": "t3"}]),
            "what it wrote, in order"
        );
        assert_eq!(
            row("at_unreadable"),
            (0, "held for the owner, not JSON".to_string())
        );
        assert_eq!(row("at_plain").0, 0);
        assert_eq!(relay(&conn), before, "relay stamps left as they were");
    }

    /// WHEN A ROW MOVED IS THIS NODE'S, SET ONCE: a run synced in finished
    /// long ago is stamped with when it arrived, and a peer's later copy of
    /// it — or of a settling message, which replaces the row — leaves that
    /// stamp; a held message approved here is stamped as it settles. A file
    /// from before the stamp gets it from its rows' own event times, its
    /// relay stamps left as they were (nothing is sent to the peers again).
    #[test]
    fn test_when_a_row_moved_is_stamped_here_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        let long_ago = "2026-01-01T00:00:00Z";
        let moved = |conn: &rusqlite::Connection, table: &str, id: &str| -> Option<String> {
            conn.query_row(
                &format!("SELECT moved_at FROM {table} WHERE id = ?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        {
            let s = Store::open(&path).unwrap();
            s.agents_sync_apply(&json!({"tasks": [{
                "id": "at_old", "agent_id": "ag_x", "request": "r", "brief": "b",
                "classes": "[]", "sensitive": 0, "status": "done", "actions": 0,
                "created_at": long_ago, "updated_at": long_ago, "finished_at": long_ago,
            }]}))
            .unwrap();
            let message = |status: &str, at: &str| {
                json!({"items": [{
                    "id": "am_old", "thread": "th_old", "sender": "agent:ag_x",
                    "sender_name": "x", "recipient": "owner", "recipient_name": "you",
                    "body": "done", "labels": [], "status": status, "settles": true,
                    "sent_at": long_ago, "updated_at": at,
                }]})
            };
            s.messages_apply(&message("held", long_ago)).unwrap();
            let conn = s.lock();
            let task_moved = moved(&conn, "agent_tasks", "at_old").expect("stamped");
            assert!(task_moved.as_str() > long_ago, "{task_moved}");
            assert!(
                moved(&conn, "agent_messages", "am_old").is_none(),
                "held: not settled"
            );
            drop(conn);
            // approved: it settles now, and is stamped so
            s.messages_apply(&message("sent", "2026-01-02T00:00:00Z"))
                .unwrap();
            let conn = s.lock();
            let message_moved = moved(&conn, "agent_messages", "am_old").expect("stamped");
            drop(conn);
            // later copies, of both, leave the stamps as they are
            std::thread::sleep(std::time::Duration::from_millis(1100));
            s.messages_apply(&message("sent", "2026-01-03T00:00:00Z"))
                .unwrap();
            s.agents_sync_apply(&json!({"tasks": [{
                "id": "at_old", "agent_id": "ag_x", "request": "r", "brief": "b",
                "classes": "[]", "sensitive": 0, "status": "failed", "actions": 0,
                "created_at": long_ago, "updated_at": "2026-01-03T00:00:00Z",
                "finished_at": "2026-01-02T00:00:00Z",
            }]}))
            .unwrap();
            let conn = s.lock();
            assert_eq!(moved(&conn, "agent_tasks", "at_old"), Some(task_moved));
            assert_eq!(
                moved(&conn, "agent_messages", "am_old"),
                Some(message_moved)
            );

            // a file from before the stamp
            conn.execute_batch(
                "DROP TRIGGER agent_tasks_moved_ins;
                 DROP TRIGGER agent_tasks_moved_upd;
                 DROP TRIGGER agent_messages_moved_ins;
                 DROP TRIGGER agent_messages_moved_upd;
                 DROP INDEX idx_agent_tasks_moved;
                 DROP INDEX idx_agent_messages_settled;
                 CREATE INDEX idx_agent_messages_settled
                     ON agent_messages(sent_at, thread) WHERE settles = 1 AND status = 'sent';
                 ALTER TABLE agent_tasks DROP COLUMN moved_at;
                 ALTER TABLE agent_messages DROP COLUMN moved_at;
                 PRAGMA user_version = 79;",
            )
            .unwrap();
        }
        let relay = |conn: &rusqlite::Connection| -> (String, String) {
            (
                conn.query_row(
                    "SELECT synced_at FROM agent_tasks WHERE id = 'at_old'",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
                conn.query_row(
                    "SELECT synced_at FROM agent_messages WHERE id = 'am_old'",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
            )
        };
        let before = {
            let conn = rusqlite::Connection::open(&path).unwrap();
            relay(&conn)
        };
        let s = Store::open(&path).unwrap();
        let conn = s.lock();
        assert_eq!(
            moved(&conn, "agent_tasks", "at_old").as_deref(),
            Some("2026-01-02T00:00:00Z"),
            "its own finish time"
        );
        assert_eq!(
            moved(&conn, "agent_messages", "am_old").as_deref(),
            Some(long_ago),
            "its own send time"
        );
        assert_eq!(relay(&conn), before, "relay stamps left as they were");
        let indexed: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM pragma_index_info('idx_agent_messages_settled')
                 WHERE name = 'moved_at'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(indexed);
        let triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'trigger' AND name LIKE '%_moved_%'
                   AND tbl_name IN ('agent_tasks', 'agent_messages')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 4);
        let relay_triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'trigger'
                   AND name IN ('agent_tasks_synced_at_upd', 'agent_messages_synced_at_upd')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(relay_triggers, 2, "the relay stamps' triggers are back");
    }

    /// A stamp `i` seconds past a fixed start.
    fn second(i: usize) -> String {
        (chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap()
            + chrono::Duration::seconds(i as i64))
        .with_timezone(&chrono::Utc)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    /// The SQLite steps one page statement took, and the ids it returned.
    fn page_work(
        conn: &rusqlite::Connection,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        id_col: usize,
    ) -> (i64, Vec<String>) {
        let mut stmt = conn.prepare(sql).unwrap();
        let ids: Vec<String> = stmt
            .query_map(params, |r| r.get(id_col))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        (
            i64::from(stmt.get_status(rusqlite::StatementStatus::VmStep)),
            ids,
        )
    }

    /// A PAGE OF WAITING BOARD ENTRIES SEEKS FROM ITS CURSOR: what one page
    /// costs doesn't grow with how many entries wait (or how many live
    /// entries the boards hold), so the digest's reading to the end grows
    /// with the entries, never with their square.
    #[test]
    fn test_a_page_of_waiting_entries_costs_the_same_however_many_wait() {
        let work = |n: usize| -> i64 {
            let s = Store::open_in_memory().unwrap();
            let conn = s.lock();
            conn.execute(
                "INSERT INTO notes_index (id, title, slug, path, kind, created_at, updated_at)
                 VALUES ('nt_board', 'launch', 'launch', 'launch.md', 'board',
                         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute_batch("BEGIN").unwrap();
            for i in 0..n {
                for (id, kind, status) in [
                    (format!("be_{i:05}"), "entry", "held"),
                    (format!("bl_{i:05}"), "entry", "live"),
                ] {
                    conn.execute(
                        "INSERT INTO board_entries
                             (id, board_id, writer, kind, body, status, created_at, updated_at)
                         VALUES (?1, 'nt_board', 'owner', ?2, 'words', ?3, ?4, ?4)",
                        rusqlite::params![id, kind, status, second(i)],
                    )
                    .unwrap();
                }
            }
            conn.execute_batch("COMMIT").unwrap();
            let from = n / 2;
            let (steps, ids) = page_work(
                &conn,
                &entries_waiting_sql(" AND n.scope != 'private'"),
                &[&10i64, &second(from), &format!("be_{from:05}")],
                0,
            );
            assert_eq!(ids.len(), 10);
            assert_eq!(ids[0], format!("be_{:05}", from + 1));
            steps
        };
        let (few, many) = (work(400), work(4000));
        assert!(
            many <= few + few / 2,
            "a page cost {few} steps with 400 waiting, {many} with 4000"
        );
    }

    /// A PAGE OF WAITING ENTRIES IS READ BY A FEW STATEMENTS, HOWEVER MANY IT
    /// HOLDS: the page's own, and one for the boards it is on — never a read
    /// of the board and the entry for each entry — and the count is one
    /// statement too, counting every one.
    #[test]
    fn test_waiting_entries_are_read_without_a_statement_per_entry() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let statements = |n: usize| -> usize {
            let s = Store::open_in_memory().unwrap();
            {
                let conn = s.lock();
                for board in ["nt_launch", "nt_ops"] {
                    conn.execute(
                        "INSERT INTO notes_index (id, title, slug, path, kind, created_at, updated_at)
                         VALUES (?1, ?1, ?1, ?1, 'board', '2026-01-01T00:00:00Z',
                                 '2026-01-01T00:00:00Z')",
                        [board],
                    )
                    .unwrap();
                }
                for i in 0..n {
                    conn.execute(
                        "INSERT INTO board_entries
                             (id, board_id, writer, kind, body, status, created_at, updated_at)
                         VALUES (?1, ?2, 'owner', 'entry', 'words', 'held', ?3, ?3)",
                        rusqlite::params![
                            format!("be_{i:05}"),
                            if i % 2 == 0 { "nt_launch" } else { "nt_ops" },
                            second(i)
                        ],
                    )
                    .unwrap();
                }
            }
            let selects = std::sync::Arc::new(AtomicUsize::new(0));
            {
                let counted = selects.clone();
                s.lock()
                    .authorizer(Some(move |ctx: AuthContext<'_>| {
                        if matches!(ctx.action, AuthAction::Select) {
                            counted.fetch_add(1, Ordering::SeqCst);
                        }
                        Authorization::Allow
                    }))
                    .unwrap();
            }
            let page = s.board_entries_waiting(None, n + 10).unwrap();
            let count = s.board_entries_waiting_count().unwrap();
            s.lock()
                .authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
                .unwrap();
            assert_eq!(page.entries.len(), n);
            assert!(page.next.is_none());
            assert!(page
                .entries
                .iter()
                .all(|(board, entry)| board.id == entry.board_id));
            assert_eq!(count, n, "every one counted");
            selects.load(Ordering::SeqCst)
        };
        let (few, many) = (statements(10), statements(400));
        assert_eq!(
            few, many,
            "a page of 10 took {few} statements, a page of 400 took {many}"
        );
    }

    /// EVERY AGENT'S APPROVALS ARE READ IN ONE WALK OF THOSE WAITING: what
    /// the roster's read of them costs doesn't grow with how many agents
    /// there are, nor with how many tasks they ran — only with what waits —
    /// and each agent gets its newest page and its whole count, the viewer's
    /// rule for a vault-open ask's tasks applied before both.
    #[test]
    fn test_every_agents_approvals_are_read_in_one_walk_however_many_agents() {
        let work = |agents: usize| -> i64 {
            let s = Store::open_in_memory().unwrap();
            let conn = s.lock();
            let task = |id: &str, agent: &str, status: &str, sensitive: bool, at: &str| {
                conn.execute(
                    "INSERT INTO agent_tasks
                         (id, agent_id, request, brief, sensitive, status, created_at, updated_at,
                          finished_at)
                     VALUES (?1, ?2, 'r', 'b', ?3, ?4, ?5, ?5,
                             CASE WHEN ?4 = 'done' THEN ?5 END)",
                    rusqlite::params![id, agent, sensitive, status, at],
                )
                .unwrap();
            };
            let approval = |id: &str, task_id: &str, at: &str| {
                conn.execute(
                    "INSERT INTO agent_approvals
                         (id, task_id, kind, summary, status, created_at, updated_at)
                     VALUES (?1, ?2, 'dispatch', 's', 'pending', ?3, ?3)",
                    rusqlite::params![id, task_id, at],
                )
                .unwrap();
            };
            conn.execute_batch("BEGIN").unwrap();
            // every agent's history
            for a in 0..agents {
                for i in 0..50 {
                    task(
                        &format!("at_{a:03}_{i:02}"),
                        &format!("ag_{a:03}"),
                        "done",
                        false,
                        &second(i),
                    );
                }
            }
            // what waits: a backlog on one agent, a few on another — one of
            // them of a vault-open ask
            for i in 0..1500 {
                task(
                    &format!("wt_{i:04}"),
                    "ag_000",
                    "proposed",
                    false,
                    &second(i),
                );
                approval(&format!("ap_{i:04}"), &format!("wt_{i:04}"), &second(i));
            }
            for (i, sensitive) in [(0, false), (1, false), (2, false), (3, true)] {
                task(
                    &format!("wb_{i}"),
                    "ag_001",
                    "proposed",
                    sensitive,
                    &second(i),
                );
                approval(&format!("bp_{i}"), &format!("wb_{i}"), &second(i));
            }
            conn.execute_batch("COMMIT").unwrap();
            let (steps, ids) = page_work(
                &conn,
                &super::super::agents::approvals_by_agent_sql(" AND COALESCE(t.sensitive, 0) = 0"),
                &[&20i64],
                0,
            );
            assert_eq!(ids.len(), 23, "{ids:?}");
            drop(conn);
            for (open, of_b) in [(false, 3), (true, 4)] {
                let cards = s.pending_approvals_by_agent(open, 20).unwrap();
                assert_eq!(cards.len(), 2, "only agents with something waiting");
                let (page, total) = &cards["ag_000"];
                assert_eq!(*total, 1500);
                let listed: Vec<&str> = page.iter().filter_map(|a| a["id"].as_str()).collect();
                let newest: Vec<String> =
                    (1480..1500).rev().map(|i| format!("ap_{i:04}")).collect();
                assert_eq!(listed, newest, "its newest page");
                let (page, total) = &cards["ag_001"];
                assert_eq!((page.len(), *total), (of_b, of_b), "open: {open}");
                assert!(page.iter().all(|a| a["agent_id"] == json!("ag_001")));
            }
            steps
        };
        let (few, many) = (work(2), work(100));
        assert!(
            many <= few + few / 2,
            "every card's approvals cost {few} steps with 2 agents, {many} with 100"
        );
    }

    /// AN AGENT'S MONTH COSTS THE SAME HOWEVER LONG ITS HISTORY: its roster
    /// card's runs (`MONTH_RUNS`) and its spend — the one read its budget's
    /// alert prices too (`AGENT_USAGE_SQL`) — are seeks to the month on the
    /// agent's own index: what they cost doesn't grow with the runs it ended
    /// in earlier months (and their ledger rows), nor with the other agents'
    /// runs and ledger rows of the same month. And they count what they
    /// should: the month's ended runs by how they ended, those the owner was
    /// asked about, and the tokens of the runs that could have spent in it.
    #[test]
    fn test_an_agents_month_costs_the_same_however_long_its_history() {
        assert!(
            MONTH_RUNS.contains(&format!("'{GOVERNANCE_DECIDER}'")),
            "the month's count repeats who decides on governance's own"
        );
        let (from, to, since) = ("2026-11-01", "2026-12-01", "2026-10-31");
        let work = |history: usize| -> (i64, i64) {
            let s = Store::open_in_memory().unwrap();
            let conn = s.lock();
            let task = |id: &str, agent: &str, status: &str, at: &str| {
                conn.execute(
                    "INSERT INTO agent_tasks
                         (id, agent_id, request, brief, status, error, created_at, updated_at,
                          finished_at)
                     VALUES (?1, ?2, 'r', 'b', ?3, CASE WHEN ?3 = 'cancelled' THEN ?5 END,
                             ?4, ?4, CASE WHEN ?3 = 'running' THEN NULL ELSE ?4 END)",
                    rusqlite::params![id, agent, status, at, STOPPED_WHY],
                )
                .unwrap();
            };
            let spent = |id: &str, task: &str, at: &str| {
                conn.execute(
                    "INSERT INTO llm_usage (id, ts, node, purpose, ref_id, provider, model, tier,
                                            input_tokens, output_tokens, cache_creation_tokens,
                                            cache_read_tokens, latency_ms, status)
                     VALUES (?1, ?2, 'local', 'agent', ?3, 'claude-code', 'claude-opus-4-8',
                             'agent', 1000, 10, 0, 0, 1, 'ok')",
                    rusqlite::params![id, at, task],
                )
                .unwrap();
            };
            let asked = |id: &str, task: &str, decided_by: Option<&str>| {
                conn.execute(
                    "INSERT INTO agent_approvals
                         (id, task_id, kind, summary, status, decided_by, created_at, updated_at)
                     VALUES (?1, ?2, 'dispatch', 's', 'approved', ?3,
                             '2026-11-02T00:00:00Z', '2026-11-02T00:00:00Z')",
                    rusqlite::params![id, task, decided_by],
                )
                .unwrap();
            };
            conn.execute_batch("BEGIN").unwrap();
            for i in 0..history {
                // its earlier months, each run with what it spent
                let at = format!("2026-{:02}-10T00:00:00Z", 1 + i % 9);
                task(&format!("at_old_{i:05}"), "ag_x", "done", &at);
                spent(&format!("lu_old_{i:05}"), &format!("at_old_{i:05}"), &at);
                asked(&format!("ap_old_{i:05}"), &format!("at_old_{i:05}"), None);
                // the other agents' month
                let now = format!("2026-11-{:02}T00:00:00Z", 2 + i % 20);
                task(&format!("at_oth_{i:05}"), "ag_y", "done", &now);
                spent(&format!("lu_oth_{i:05}"), &format!("at_oth_{i:05}"), &now);
            }
            // its month: two done (one the owner was asked about, one decided
            // by governance alone), one failed, one ended by its stop, one
            // still running — and a run that ended the day before the month
            // began, whose tokens were recorded before it ended
            task("at_ok", "ag_x", "done", "2026-11-03T00:00:00Z");
            asked("ap_ok", "at_ok", Some("human:dashboard"));
            task("at_auto", "ag_x", "done", "2026-11-04T00:00:00Z");
            asked("ap_auto", "at_auto", Some(GOVERNANCE_DECIDER));
            task("at_bad", "ag_x", "failed", "2026-11-05T00:00:00Z");
            // a run whose only ask was a message held for the owner
            task("at_held", "ag_x", "done", "2026-11-05T12:00:00Z");
            conn.execute(
                "UPDATE agent_tasks SET held_writes = 1 WHERE id = ?1",
                ["at_held"],
            )
            .unwrap();
            task("at_stop", "ag_x", "cancelled", "2026-11-06T00:00:00Z");
            task("at_run", "ag_x", "running", "2026-11-07T00:00:00Z");
            task("at_eve", "ag_x", "done", "2026-10-31T12:00:00Z");
            for (id, task_id, at) in [
                ("lu_ok", "at_ok", "2026-11-03T00:00:00Z"),
                ("lu_bad", "at_bad", "2026-11-05T00:00:00Z"),
                ("lu_run", "at_run", "2026-11-07T00:00:00Z"),
                ("lu_eve", "at_eve", "2026-10-31T11:00:00Z"),
            ] {
                spent(id, task_id, at);
            }
            conn.execute_batch("COMMIT").unwrap();
            let steps = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> (i64, Vec<i64>) {
                let mut stmt = conn.prepare(sql).unwrap();
                let mut rows = stmt.query(params).unwrap();
                let mut first = Vec::new();
                while let Some(row) = rows.next().unwrap() {
                    // every column of the runs' one row; the tokens of each model
                    let cols = row.as_ref().column_count();
                    for c in 0..cols {
                        if let Ok(n) = row.get::<_, i64>(c) {
                            first.push(n);
                        }
                    }
                }
                drop(rows);
                (
                    i64::from(stmt.get_status(rusqlite::StatementStatus::VmStep)),
                    first,
                )
            };
            let (runs, counted) = steps(MONTH_RUNS, &[&"ag_x", &from, &to, &true, &STOPPED_WHY]);
            assert_eq!(
                counted,
                vec![5, 3, 1, 1, 1, 0, 2],
                "runs, ok, failed, cancelled, stopped, refused, asked"
            );
            let (usage, tokens) = steps(
                super::super::charters::AGENT_USAGE_SQL,
                &[&"ag_x", &from, &to, &since],
            );
            assert_eq!(
                tokens,
                vec![3000, 30, 0, 0],
                "the month's three runs that spent, and nothing of its history"
            );
            (runs, usage)
        };
        let ((runs_few, usage_few), (runs_many, usage_many)) = (work(200), work(2000));
        assert!(
            runs_many <= runs_few + runs_few / 2,
            "the month's runs cost {runs_few} steps with 200 earlier runs, {runs_many} with 2000"
        );
        assert!(
            usage_many <= usage_few + usage_few / 2,
            "the month's spend cost {usage_few} steps with 200 earlier runs, {usage_many} with 2000"
        );
    }

    /// A CROWDED SECOND IS READ A PAGE AT A TIME: the first page of threads
    /// after a mark, and a page of the runs or the threads of one second
    /// past its row or thread name, each stop once full, so what they cost
    /// doesn't grow with how many share that second.
    #[test]
    fn test_a_page_of_a_crowded_second_costs_the_same_however_many_share_it() {
        let guard = " AND e.scope != 'private'";
        let work = |n: usize| -> (i64, i64, i64) {
            let s = Store::open_in_memory().unwrap();
            let conn = s.lock();
            let at = second(0);
            conn.execute_batch("BEGIN").unwrap();
            for i in 0..n {
                conn.execute(
                    "INSERT INTO agent_tasks
                         (id, agent_id, request, brief, status, created_at, updated_at,
                          finished_at, moved_at)
                     VALUES (?1, 'ag_x', 'r', 'b', 'done', ?2, ?2, ?2, ?2)",
                    rusqlite::params![format!("at_{i:05}"), at],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO agent_messages
                         (id, thread, sender, recipient, body, status, settles, sent_at,
                          updated_at, moved_at)
                     VALUES (?1, ?2, 'agent:ag_x', 'owner', 'done', 'sent', 1, ?3, ?3, ?3)",
                    rusqlite::params![format!("am_{i:05}"), format!("th_{i:05}"), at],
                )
                .unwrap();
            }
            conn.execute_batch("COMMIT").unwrap();
            let from = n / 2;
            let row: i64 = conn
                .query_row(
                    "SELECT rowid FROM agent_tasks WHERE id = ?1",
                    [format!("at_{from:05}")],
                    |r| r.get(0),
                )
                .unwrap();
            let (runs, ids) = page_work(
                &conn,
                &format!("SELECT id {RUNS_IN_SECOND} ORDER BY rowid LIMIT ?4"),
                &[&at, &row, &false, &13i64],
                0,
            );
            assert_eq!(ids.len(), 13);
            assert_eq!(ids[0], format!("at_{:05}", from + 1));
            let (threads, ids) = page_work(
                &conn,
                &settled_in_second_sql(guard),
                &[&at, &format!("th_{from:05}"), &13i64],
                0,
            );
            assert_eq!(ids.len(), 13);
            assert_eq!(ids[0], format!("th_{:05}", from + 1));
            let (first, ids) = page_work(
                &conn,
                &settled_between_sql(guard),
                &[&"2025-12-31T23:59:59Z", &13i64],
                0,
            );
            assert_eq!(ids.len(), 13);
            assert_eq!(ids[0], "th_00000");
            (runs, threads, first)
        };
        let ((runs_few, threads_few, first_few), (runs_many, threads_many, first_many)) =
            (work(400), work(4000));
        assert!(
            runs_many <= runs_few + runs_few / 2,
            "a page of runs cost {runs_few} steps with 400 in the second, {runs_many} with 4000"
        );
        assert!(
            first_many <= first_few + first_few / 2,
            "the first page of threads cost {first_few} steps with 400 in the second, \
             {first_many} with 4000"
        );
        assert!(
            threads_many <= threads_few + threads_few / 2,
            "a page of threads cost {threads_few} steps with 400 in the second, \
             {threads_many} with 4000"
        );
    }
}
