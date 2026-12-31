//! STANDING ORDERS (v78) — the store side. An order is work that keeps
//! moving without the owner asking each time: an agent, the owner's
//! objective, what to report, a schedule and/or a trigger, an optional
//! PROCEDURE (a script at the git commit the owner approved — run by the
//! daemon from that commit, with no model call), and an enabled flag. The
//! daemon (`agents/orders.rs`, `agents/procedure.rs`) checks the schedule,
//! trigger and procedure shapes, decides when a run is due, and runs it;
//! this module keeps the rows and makes the decisions that must be atomic.
//!
//! - `orders` is OPERATIONAL state: mirrored between the owner's nodes
//!   (last-writer-wins by `updated_at`), journaled with a full post-image on
//!   every create, change and delete, and deleted across nodes only by the
//!   journal's tombstone (stamped never before the row it removes). Only
//!   the owner's edits — and a move's pause — move `updated_at`: the
//!   scheduler never writes the row.
//! - AN ORDER RUNS ON ONE NODE: `host`, the node it was last switched on
//!   (made, resumed or given to another agent) on, which must be where its
//!   agent lives and what the agent directory names as its host. Every run
//!   is made (`create_order_task`) and started (`Store::start_agent_task`)
//!   only while the order is on, its host is the node asking, and the
//!   directory there names that node — each checked in the same store
//!   operation as the write, so a pause can't pass either.
//! - SWITCHING AN ORDER OFF (a pause, a move's pause, giving it to another
//!   agent, deleting it) cancels its runs that haven't started: nothing of
//!   it runs while it is off, and a resume starts fresh (`resumed_at`: no
//!   slot before it runs; each run keeps the generation it was made in —
//!   `ORDER_GEN`, the host and `resumed_at`, which every switch-on stamps
//!   by its node's clock, past every one that host gave it before
//!   (`since_on`; never past another host's, whose clock may run ahead) —
//!   and none made in another starts or counts as open, whatever the clocks
//!   of the nodes say).
//! - Each RUN is an agent task (`agent_tasks.order_id`, `order_slot` =
//!   `<kind>@<RFC 3339 UTC>`), made with a task id derived from the order,
//!   the kind and the time (`order_task_id`) and inserted only if absent.
//! - WHAT A TRIGGER CONSUMED (`order_consumed`): per order, each memory or
//!   notification a run was started with, written in the same transaction
//!   as the run — a memory kept for good, a notification `CONSUMED_DAYS`
//!   (older ones are never looked at). It stays on the node that hosts
//!   the order's agent — nowhere else fires it — and a move carries it.

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::clearance::ContentLabel;
use super::{record_mutation, Actor, AgentTaskRow, Store, ACTION_CLASSES};
use crate::time::now_utc;

/// A procedure run: the daemon runs the order's approved script, no model.
pub const PRESET_PROCEDURE: &str = "procedure";

/// The kinds of run an order makes (the part of `order_slot` before `@`).
pub const RUN_KINDS: &[&str] = &[
    // its schedule's slot came (or passed while the node was down)
    "scheduled",
    // its trigger fired
    "trigger",
    // the owner said "run now"
    "now",
    // its procedure failed: the agent is asked to fix it
    "fix",
    // the owner marked the procedure's inputs changed
    "inputs",
];

const NAME_CHARS: usize = 60;
const OBJECTIVE_CHARS: usize = 4000;
const REPORT_CHARS: usize = 2000;
/// The most of a run's brief a task keeps, in characters. A brief built
/// for an order (the daemon's `fix_brief`) fits itself within it, so its
/// fences and its last instructions are never the part cut off.
pub const ORDER_BRIEF_CHARS: usize = 8000;
/// How long a NOTIFICATION a trigger consumed is kept (`order_consumed`):
/// a notification raised longer ago than this is never looked at
/// (`notifications_unconsumed`), so forgetting it hands nothing on twice. A
/// MEMORY one consumed is kept for good (`kept_for_good`): an episode
/// trigger looks at every memory that arrives, however long ago it first
/// arrived elsewhere — a node can be out of touch for months.
pub const CONSUMED_DAYS: i64 = 90;

/// What a trigger consumed that is kept whatever its age (a memory), in SQL
/// over the `order_consumed` column `item` names.
fn kept_for_good(item: &str) -> String {
    format!("substr({item}, 1, 8) = 'episode:'")
}

/// One standing order, as stored. `schedule`, `trigger` and `procedure`
/// are the daemon's checked JSON (None = not set).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderRow {
    pub id: String,
    pub agent_id: String,
    pub name: String,
    pub objective: String,
    pub report: String,
    pub schedule: Option<Value>,
    pub trigger: Option<Value>,
    pub procedure: Option<Value>,
    /// The kinds of action an agent run of this order says it needs (what
    /// the dispatch decision is judged on, beside what the harness can do).
    pub needs: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    /// The node (id) it runs on: where it was last switched on.
    #[serde(default)]
    pub host: Option<String>,
    /// When it was last switched on: no slot before it runs, and no run
    /// made in an earlier generation (`ORDER_GEN`) starts.
    #[serde(default)]
    pub resumed_at: Option<String>,
}

/// An order as the owner gives it (already checked by the daemon).
#[derive(Debug, Clone, Default)]
pub struct OrderIn {
    pub agent_id: String,
    pub name: String,
    pub objective: String,
    pub report: String,
    pub schedule: Option<Value>,
    pub trigger: Option<Value>,
    pub procedure: Option<Value>,
    pub needs: Vec<String>,
    pub enabled: bool,
    /// The node switching it on (this node, where its agent lives): taken
    /// only when this write switches it on — from off, onto another agent,
    /// or, while it is on, onto this node from another.
    pub host: Option<String>,
    /// An edit: the order as it was read when the edit was made. The edit is
    /// refused when the order holds anything else by the time it is written
    /// — a pause, a move's pause or a peer's change that landed since —
    /// never written over it. The whole row, never its stamp alone: a peer's
    /// change can land under the same stamp (the mirror settles a tie to the
    /// greater copy). None: written over whatever is held.
    pub based_on: Option<OrderRow>,
}

const ORDER_COLS: &str = "id, agent_id, name, objective, report, schedule, trigger, procedure,
     needs, enabled, created_at, updated_at, host, resumed_at";

fn json_col(raw: Option<String>) -> Option<Value> {
    raw.and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .filter(|v| !v.is_null())
}

fn row_to_order(row: &rusqlite::Row) -> rusqlite::Result<OrderRow> {
    Ok(OrderRow {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        name: row.get(2)?,
        objective: row.get(3)?,
        report: row.get(4)?,
        schedule: json_col(row.get(5)?),
        trigger: json_col(row.get(6)?),
        procedure: json_col(row.get(7)?),
        needs: serde_json::from_str(&row.get::<_, String>(8)?).unwrap_or_default(),
        enabled: row.get::<_, i64>(9)? != 0,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        host: row.get(12)?,
        resumed_at: row.get(13)?,
    })
}

/// Text the owner wrote, on its lines, trimmed and within `max` characters.
fn owner_text(raw: &str, what: &str, max: usize, required: bool) -> Result<String> {
    let text = raw.trim().to_string();
    if required && text.is_empty() {
        return Err(anyhow!("say {what}"));
    }
    if text.chars().count() > max {
        return Err(anyhow!("{what} is at most {max} characters"));
    }
    Ok(text)
}

/// The input, checked for what the store can check: the texts, the agent
/// id's shape, the kinds of action, and that something makes it run.
fn checked(input: &OrderIn) -> Result<OrderIn> {
    if !super::clearance::agent_id_shaped(&input.agent_id) {
        return Err(anyhow!("an order belongs to one agent"));
    }
    let name = crate::one_line(input.name.trim());
    if name.is_empty() || name.chars().count() > NAME_CHARS {
        return Err(anyhow!(
            "an order needs a name of up to {NAME_CHARS} characters"
        ));
    }
    let objective = owner_text(
        &input.objective,
        "what the order is for",
        OBJECTIVE_CHARS,
        true,
    )?;
    let report = owner_text(&input.report, "what to report", REPORT_CHARS, false)?;
    if input.schedule.is_none() && input.trigger.is_none() {
        return Err(anyhow!(
            "an order needs a schedule, a trigger, or both — otherwise it never runs"
        ));
    }
    let mut needs: Vec<String> = Vec::new();
    for class in &input.needs {
        if !ACTION_CLASSES.contains(&class.as_str()) {
            return Err(anyhow!(
                "{class:?} isn't a kind of action (one of {ACTION_CLASSES:?})"
            ));
        }
        if !needs.contains(class) {
            needs.push(class.clone());
        }
    }
    needs.sort();
    Ok(OrderIn {
        name,
        objective,
        report,
        needs,
        ..input.clone()
    })
}

/// The node an order switched on now runs on (refused without one).
fn switching_on_host(input: &OrderIn) -> Result<String> {
    input
        .host
        .clone()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| anyhow!("an order is switched on only where its agent lives"))
}

fn json_text(v: &Option<Value>) -> Option<String> {
    v.as_ref().filter(|v| !v.is_null()).map(|v| v.to_string())
}

/// The id of an order's run of one kind at one time: the same on every
/// node, so two firings of one slot make one task.
pub fn order_task_id(order_id: &str, slot: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"order-run\n");
    hasher.update(order_id.as_bytes());
    hasher.update(b"\n");
    hasher.update(slot.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("at_{hex}")
}

/// `<kind>@<time>` — the slot an order's run is for.
pub fn order_slot(kind: &str, at: &str) -> String {
    format!("{kind}@{at}")
}

/// The kind and the time of a slot (`scheduled`, `2026-11-15T07:00:00Z`).
pub fn parse_order_slot(slot: &str) -> Option<(&str, &str)> {
    let (kind, at) = slot.split_once('@')?;
    RUN_KINDS.contains(&kind).then_some((kind, at))
}

/// A new run of an order, as the daemon hands it to the store.
#[derive(Debug, Clone)]
pub struct OrderTask<'a> {
    pub order_id: &'a str,
    pub agent_id: &'a str,
    /// The node it runs on: the order's host (`create_order_task` makes it
    /// only while that is so).
    pub host: &'a str,
    /// `<kind>@<time>` (`order_slot`)
    pub slot: &'a str,
    pub request: &'a str,
    pub brief: &'a str,
    pub classes: &'a [String],
    pub tainted: Option<&'a str>,
    pub taint_labels: &'a [ContentLabel],
    pub brief_limited: Option<&'a str>,
    pub brief_labels: &'a [ContentLabel],
    /// None = an agent run; `procedure` = the daemon runs the script.
    pub preset: Option<&'a str>,
    /// What its trigger consumed (`episode:<id>`, `notice:<id>@<ts>`),
    /// recorded with the run.
    pub consumed: &'a [String],
}

/// THE ORDER STANDS FOR A NODE: on, its agent's, its host that node, the
/// agent directory there naming that node as the agent's live host, and its
/// agent not stopped (v80 — `supervision::stopped_sql("g")` written out, a
/// test keeps the two the same; read in the same transaction as the run it
/// makes). `?1` order, `?2` agent, `?3` node.
pub(crate) const ORDER_STANDS: &str = "SELECT 1 FROM orders o WHERE o.id = ?1 AND o.agent_id = ?2
       AND o.enabled = 1 AND o.host = ?3
       AND EXISTS (SELECT 1 FROM agent_directory d
                   WHERE d.agent_id = o.agent_id AND d.node_id = ?3 AND d.removed = 0)
       AND NOT EXISTS (SELECT 1 FROM governance g WHERE g.id = o.agent_id
                   AND g.stop IS NOT NULL
                   AND (json_valid(g.stop) = 0 OR json_type(g.stop, '$.stopped') IS NOT 'false'))";

/// AN ORDER'S GENERATION, of the order row `o`: where and since when it was
/// last switched on (`<host>@<resumed_at>`). Each run keeps the one it was
/// made in (`agent_tasks.order_gen`); it starts, and counts as open, only
/// while the order is still in it (`order_gen`, `start_agent_task`) — never
/// by comparing one node's clock with another's.
pub(crate) const ORDER_GEN: &str = "(o.host || '@' || COALESCE(o.resumed_at, ''))";

/// The generation an order is in (`ORDER_GEN`, in Rust).
pub(crate) fn order_gen(host: Option<&str>, resumed_at: Option<&str>) -> Option<String> {
    host.map(|h| format!("{h}@{}", resumed_at.unwrap_or("")))
}

/// AN ORDER'S OPEN RUN: the ids of the runs of order `?1` still open — made,
/// waiting or running — in the generation it is in (`ORDER_GEN`), and any
/// run of it that is running, whatever generation made it (`and` narrows it
/// further). ONE RULE, read where a run is made (`create_order_task`) and
/// where one starts (`start_agent_task`), each in the same store operation
/// as its write: an order never has a second run behind an open one, of any
/// kind, nor one that arrived from another node.
pub(crate) fn open_runs_sql(and: &str) -> String {
    format!(
        "SELECT t.id FROM agent_tasks t LEFT JOIN orders o ON o.id = t.order_id
         WHERE t.order_id = ?1 AND t.status IN ('proposed', 'queued', 'running')
           AND (t.status = 'running' OR t.order_gen = {ORDER_GEN}){and}"
    )
}

/// SINCE WHEN AN ORDER SWITCHED ON AT `host` (this node) RUNS — its
/// `resumed_at`, which is also where its schedule counts from: this node's
/// clock, but past every `resumed_at` this host gave the order before, so
/// each switch-on is a generation of its own (`ORDER_GEN`) whatever the
/// clock did (stamps have whole seconds; A, then B, then A again in one
/// second would otherwise name A's first generation again). Those are kept
/// node-local (`orders.since.<id>@<host>` in `consolidation_state`), with the
/// held row's when it names this host. Another host's stamp never moves it:
/// its generations name that host, and its clock may run ahead — a day
/// ahead, it would hold this node's schedule back a day. Call with the store
/// lock held; it records what it returns.
fn since_on(
    conn: &rusqlite::Connection,
    id: &str,
    host: &str,
    held: Option<&OrderRow>,
) -> Result<String> {
    let recorded: Option<String> = conn
        .query_row(
            "SELECT value FROM consolidation_state WHERE key = ?1",
            [format!("orders.since.{id}@{host}")],
            |r| r.get(0),
        )
        .optional()?;
    let held_here = held
        .filter(|o| o.host.as_deref() == Some(host))
        .and_then(|o| o.resumed_at.clone());
    let since = match recorded.into_iter().chain(held_here).max() {
        Some(before) => super::repair::stamp_after(&before),
        None => now_utc(),
    };
    record_since(conn, id, host, &since)?;
    Ok(since)
}

/// Keep the `resumed_at` this host gave an order (`since_on`).
fn record_since(conn: &rusqlite::Connection, id: &str, host: &str, since: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO consolidation_state (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [format!("orders.since.{id}@{host}").as_str(), since],
    )?;
    Ok(())
}

/// Cancel the runs of these orders that haven't started (made, or waiting
/// in the queue), journaled, and deny the approvals waiting on them — a run
/// that can never start leaves no "waiting for your OK" behind, whose
/// approve would fail and whose "don't" would write over why it ended. Each
/// is stamped past its own stamp (stamps have whole seconds, and the agents
/// leg keeps only a newer row), so the close reaches every node. Call with
/// the store lock held.
fn cancel_unstarted(
    conn: &rusqlite::Connection,
    actor: &Actor,
    order_ids: &[String],
    why: &str,
) -> Result<usize> {
    let now = now_utc();
    let mut cancelled = 0;
    for order_id in order_ids {
        let ids: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT id FROM agent_tasks WHERE order_id = ?1
                   AND status IN ('proposed', 'queued')",
            )?;
            let rows = stmt.query_map([order_id], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for id in ids {
            conn.execute(
                &format!(
                    "UPDATE agent_tasks SET status = 'cancelled', error = ?2,
                         updated_at = {}, finished_at = ?3
                     WHERE id = ?1 AND status IN ('proposed', 'queued')",
                    super::agents::task_stamp_sql(3)
                ),
                rusqlite::params![id, why, now],
            )?;
            super::journal_row(conn, actor, "agent_task", "agent_tasks", &id, "update")?;
            super::agent_log::log_task(conn, actor, &id, "queued")?;
            cancelled += 1;
            let waiting: Vec<(String, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT id, updated_at FROM agent_approvals
                     WHERE task_id = ?1 AND status = 'pending'",
                )?;
                let rows = stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<std::result::Result<_, _>>()?
            };
            for (approval, stamped) in waiting {
                let at = super::repair::stamp_after(&stamped);
                conn.execute(
                    "UPDATE agent_approvals SET status = 'denied', decided_by = ?2,
                         decided_at = ?3, updated_at = ?3
                     WHERE id = ?1 AND status = 'pending'",
                    rusqlite::params![approval, actor.actor, at],
                )?;
                super::journal_row(
                    conn,
                    actor,
                    "agent_approval",
                    "agent_approvals",
                    &approval,
                    "update",
                )?;
            }
        }
    }
    Ok(cancelled)
}

/// Switch every order of an agent off — each journaled, its stamp moved
/// past its own, so the pause reaches every node — and cancel the runs of
/// its orders that haven't started. Call inside the caller's transaction
/// (`pause_agent_orders`, and the stop switch — store/supervision.rs). The
/// number of orders paused.
pub(crate) fn pause_orders_in(
    conn: &rusqlite::Connection,
    actor: &Actor,
    agent_id: &str,
    why: &str,
) -> Result<usize> {
    let on: Vec<(String, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, updated_at FROM orders WHERE agent_id = ?1 AND enabled = 1")?;
        let rows = stmt.query_map([agent_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    for (id, updated_at) in &on {
        let at = super::repair::stamp_after(updated_at);
        conn.execute(
            "UPDATE orders SET enabled = 0, updated_at = ?2 WHERE id = ?1",
            rusqlite::params![id, at],
        )?;
        super::journal_row(conn, actor, "order", "orders", id, "update")?;
        record_mutation(
            conn,
            actor,
            "order_paused",
            &format!("order_paused:{id}:{at}"),
            &json!({"id": id, "why": why}),
        )?;
    }
    let all: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM orders WHERE agent_id = ?1
             UNION SELECT DISTINCT order_id FROM agent_tasks
             WHERE agent_id = ?1 AND order_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([agent_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    cancel_unstarted(conn, actor, &all, why)?;
    Ok(on.len())
}

impl Store {
    /* ————— the orders ————— */

    pub fn orders(&self) -> Result<Vec<OrderRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ORDER_COLS} FROM orders ORDER BY created_at, id"
        ))?;
        let rows = stmt.query_map([], row_to_order)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// One agent's orders (`idx_orders_agent`), in `orders`' order.
    pub fn orders_of_agent(&self, agent_id: &str) -> Result<Vec<OrderRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ORDER_COLS} FROM orders WHERE agent_id = ?1 ORDER BY created_at, id"
        ))?;
        let rows = stmt.query_map([agent_id], row_to_order)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    pub fn order(&self, id: &str) -> Result<Option<OrderRow>> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {ORDER_COLS} FROM orders WHERE id = ?1"),
            [id],
            row_to_order,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Make an order (the daemon has checked the owner, the vault and the
    /// shapes). One made on runs on `input.host`, from now. Journaled with
    /// its full post-image.
    pub fn order_create(&self, actor: &Actor, input: &OrderIn) -> Result<OrderRow> {
        let input = checked(input)?;
        let host = if input.enabled {
            Some(switching_on_host(&input)?)
        } else {
            None
        };
        let id = format!("or_{}", uuid::Uuid::new_v4().simple());
        let now = now_utc();
        let conn = self.lock();
        if let Some(host) = &host {
            record_since(&conn, &id, host, &now)?;
        }
        conn.execute(
            "INSERT INTO orders (id, agent_id, name, objective, report, schedule, trigger,
                 procedure, needs, enabled, created_at, updated_at, host, resumed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13)",
            rusqlite::params![
                id,
                input.agent_id,
                input.name,
                input.objective,
                input.report,
                json_text(&input.schedule),
                json_text(&input.trigger),
                json_text(&input.procedure),
                json!(input.needs).to_string(),
                input.enabled as i64,
                now,
                host,
                host.as_ref().map(|_| now.clone()),
            ],
        )?;
        super::journal_row(&conn, actor, "order", "orders", &id, "create")?;
        record_mutation(
            &conn,
            actor,
            "order_created",
            &format!("order_created:{id}"),
            &json!({"id": id, "agent": input.agent_id, "name": input.name}),
        )?;
        drop(conn);
        self.order(&id)?
            .ok_or_else(|| anyhow!("order vanished after write"))
    }

    /// Replace an order's fields (its id and creation stay). The stamp
    /// moves past the one it replaces, so the edit wins on every node. An
    /// edit that switches it ON (from off, onto another agent, or — on
    /// already — onto another host) takes `input.host` and starts fresh
    /// from now; one that switches it OFF (or gives it to another agent,
    /// or another host) cancels its runs that haven't started. Any other
    /// edit keeps where and since when it runs.
    ///
    /// ONE TRANSACTION: the order is read, compared with what the edit was
    /// made from (`input.based_on`, the whole row — a peer's change can keep
    /// the stamp) and written in one store operation, so a pause (the
    /// owner's, a move's) or a peer's change that lands between the caller's
    /// look and this write refuses the edit — it is never written over, nor
    /// switched on again from a stale look.
    pub fn order_update(&self, actor: &Actor, id: &str, input: &OrderIn) -> Result<OrderRow> {
        let input = checked(input)?;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let held = tx
            .query_row(
                &format!("SELECT {ORDER_COLS} FROM orders WHERE id = ?1"),
                [id],
                row_to_order,
            )
            .optional()?
            .ok_or_else(|| anyhow!("no such order"))?;
        if input.based_on.as_ref().is_some_and(|seen| *seen != held) {
            return Err(anyhow!(
                "the order changed since it was read (paused, moved or edited elsewhere) — \
                 look at it again"
            ));
        }
        let other_agent = held.agent_id != input.agent_id;
        // on already, but for another node: switched on where `input.host`
        // names (the daemon names a host only for a switch-on — here, a
        // resume where its agent lives), as a generation of its own
        let rehosted = input.enabled
            && held.enabled
            && !other_agent
            && input
                .host
                .as_deref()
                .is_some_and(|h| held.host.as_deref() != Some(h));
        let switching_on = input.enabled && (!held.enabled || other_agent || rehosted);
        let switching_off = held.enabled && (!input.enabled || other_agent);
        let at = super::repair::stamp_after(&held.updated_at);
        let host = if switching_on {
            Some(switching_on_host(&input)?)
        } else {
            None
        };
        // since when: this node's clock (the LWW stamp can run ahead of it),
        // past every switch-on of this host before (`since_on`), so each
        // switch-on is a generation of its own (`ORDER_GEN`)
        let (host, resumed_at) = match host {
            Some(host) => {
                let since = since_on(&tx, id, &host, Some(&held))?;
                (Some(host), Some(since))
            }
            None => (held.host.clone(), held.resumed_at.clone()),
        };
        tx.execute(
            "UPDATE orders SET agent_id = ?2, name = ?3, objective = ?4, report = ?5,
                 schedule = ?6, trigger = ?7, procedure = ?8, needs = ?9, enabled = ?10,
                 updated_at = ?11, host = ?12, resumed_at = ?13
             WHERE id = ?1",
            rusqlite::params![
                id,
                input.agent_id,
                input.name,
                input.objective,
                input.report,
                json_text(&input.schedule),
                json_text(&input.trigger),
                json_text(&input.procedure),
                json!(input.needs).to_string(),
                input.enabled as i64,
                at,
                host,
                resumed_at,
            ],
        )?;
        if switching_off || rehosted {
            let why = if other_agent {
                "its standing order now belongs to another agent"
            } else if rehosted {
                "its standing order was resumed on another node"
            } else {
                "its standing order was paused"
            };
            cancel_unstarted(&tx, actor, &[id.to_string()], why)?;
        }
        super::journal_row(&tx, actor, "order", "orders", id, "update")?;
        record_mutation(
            &tx,
            actor,
            "order_changed",
            &format!("order_changed:{id}:{at}"),
            &json!({"id": id, "name": input.name, "enabled": input.enabled}),
        )?;
        tx.commit()?;
        drop(conn);
        self.order(id)?
            .ok_or_else(|| anyhow!("order vanished after write"))
    }

    /// Delete an order: its runs that haven't started are cancelled, its
    /// tombstone is journaled (stamped never before the row's own stamp, so
    /// it removes the row on every node), then the row goes. Its other runs
    /// stay, as history.
    pub fn order_delete(&self, actor: &Actor, id: &str) -> Result<Option<OrderRow>> {
        let Some(held) = self.order(id)? else {
            return Ok(None);
        };
        let now = now_utc();
        let at = if now >= held.updated_at {
            now
        } else {
            held.updated_at.clone()
        };
        let conn = self.lock();
        cancel_unstarted(
            &conn,
            actor,
            &[id.to_string()],
            "its standing order was deleted",
        )?;
        let post = super::row_as_json(&conn, "orders", id)?;
        super::journal_op_at(&conn, actor, "order", id, "delete", post.as_ref(), &at)?;
        conn.execute("DELETE FROM orders WHERE id = ?1", [id])?;
        conn.execute("DELETE FROM order_consumed WHERE order_id = ?1", [id])?;
        record_mutation(
            &conn,
            actor,
            "order_deleted",
            &format!("order_deleted:{id}"),
            &json!({"id": id, "name": held.name}),
        )?;
        Ok(Some(held))
    }

    /// A MOVE PAUSES AN AGENT'S ORDERS: every order of it that is on is
    /// switched off (journaled, its stamp moved past its own, so the pause
    /// reaches every node) and the runs of its orders that haven't started
    /// are cancelled — in one transaction, so no run is made or started
    /// past it (`create_order_task`, `start_agent_task`). They run again
    /// only once the owner resumes them where the agent landed. With
    /// `refuse_if_running`, a task of the agent that is running refuses it
    /// (the node it leaves: a run in flight finishes there, before the
    /// move). The number of orders paused.
    pub fn pause_agent_orders(
        &self,
        actor: &Actor,
        agent_id: &str,
        refuse_if_running: bool,
        why: &str,
    ) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if refuse_if_running {
            let running: bool = tx
                .query_row(
                    "SELECT 1 FROM agent_tasks WHERE agent_id = ?1 AND status = 'running' LIMIT 1",
                    [agent_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if running {
                return Err(anyhow!(
                    "it's working on a task right now — move it when that's done"
                ));
            }
        }
        let paused = pause_orders_in(&tx, actor, agent_id, why)?;
        tx.commit()?;
        Ok(paused)
    }

    /* ————— its runs ————— */

    /// Make one run of an order — only while the order STANDS for the run's
    /// node (`ORDER_STANDS`: on, the agent's, hosted there, named there by
    /// the directory), no run of it is open (`open_runs_sql` — of any kind:
    /// scheduled, trigger, now, inputs, fix) and no task holds its id yet,
    /// all checked in the same transaction as the write: a pause, a move or
    /// a run made a moment before can't pass it. What its trigger consumed
    /// is recorded with it. Journaled like any task. The task when this call
    /// made it; None when the order doesn't stand there, a run of it is
    /// open, or the slot's run exists.
    pub fn create_order_task(
        &self,
        actor: &Actor,
        task: &OrderTask,
    ) -> Result<Option<AgentTaskRow>> {
        let Some((kind, _)) = parse_order_slot(task.slot) else {
            return Err(anyhow!("{:?} isn't an order's slot", task.slot));
        };
        if task
            .preset
            .is_some_and(|p| p != PRESET_PROCEDURE || kind == "fix" || kind == "inputs")
        {
            return Err(anyhow!("a {kind} run is an agent run"));
        }
        let classes: Vec<String> = task
            .classes
            .iter()
            .map(|c| {
                if ACTION_CLASSES.contains(&c.as_str()) {
                    c.clone()
                } else {
                    "other".into()
                }
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let id = order_task_id(task.order_id, task.slot);
        let now = now_utc();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let stands = tx
            .query_row(
                ORDER_STANDS,
                rusqlite::params![task.order_id, task.agent_id, task.host],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !stands {
            return Ok(None);
        }
        // never a second run behind an open one
        let open = tx
            .query_row(&open_runs_sql(" LIMIT 1"), [task.order_id], |_| Ok(()))
            .optional()?
            .is_some();
        if open {
            return Ok(None);
        }
        let made = tx.execute(
            &format!(
                "INSERT OR IGNORE INTO agent_tasks (id, ask_id, agent_id, request, brief, classes,
                     tainted, sensitive, status, created_at, updated_at, taint_labels,
                     brief_limited, brief_labels, preset, order_id, order_slot, order_gen,
                     recipe, checks)
                 VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, 0, 'proposed', ?7, ?7, ?8, ?9, ?10, ?11,
                         ?12, ?13, (SELECT {ORDER_GEN} FROM orders o WHERE o.id = ?12),
                         (SELECT recipe FROM orders o WHERE o.id = ?12),
                         -- a run carries its order's checks, frozen as the
                         -- order holds them now (v82); a fix run mends the
                         -- procedure, so the order's checks aren't its own
                         CASE WHEN ?13 LIKE 'fix@%' THEN NULL
                              ELSE (SELECT checks FROM orders o WHERE o.id = ?12) END)"
            ),
            rusqlite::params![
                id,
                task.agent_id,
                task.request.chars().take(4000).collect::<String>(),
                task.brief
                    .chars()
                    .take(ORDER_BRIEF_CHARS)
                    .collect::<String>(),
                json!(classes).to_string(),
                task.tainted,
                now,
                serde_json::to_string(&super::agents::capped_labels(task.taint_labels))?,
                task.brief_limited,
                serde_json::to_string(&super::agents::brief_labels_kept(task.brief_labels))?,
                task.preset,
                task.order_id,
                task.slot,
            ],
        )? > 0;
        if !made {
            return Ok(None);
        }
        super::journal_row(&tx, actor, "agent_task", "agent_tasks", &id, "create")?;
        for item in task.consumed {
            tx.execute(
                "INSERT OR IGNORE INTO order_consumed (order_id, item, at) VALUES (?1, ?2, ?3)",
                rusqlite::params![task.order_id, item, now],
            )?;
        }
        tx.execute(
            &format!(
                "DELETE FROM order_consumed WHERE order_id = ?1 AND at < ?2 AND NOT ({})",
                kept_for_good("item")
            ),
            rusqlite::params![task.order_id, consumed_cutoff()],
        )?;
        tx.commit()?;
        drop(conn);
        self.agent_task(&id)
    }

    /// An order's runs, newest first (made here or arrived, in that order).
    pub fn order_runs(&self, order_id: &str, limit: usize) -> Result<Vec<AgentTaskRow>> {
        let ids: Vec<String> = {
            let conn = self.lock();
            let mut stmt = conn.prepare(
                "SELECT id FROM agent_tasks WHERE order_id = ?1
                 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![order_id, limit as i64], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            if let Some(task) = self.agent_task(&id)? {
                out.push(task);
            }
        }
        Ok(out)
    }

    /* ————— what its trigger consumed ————— */

    /// Which of these items (`episode:<id>`, `notice:<id>@<ts>`) a run of
    /// this order was already started with.
    pub fn order_consumed_among(
        &self,
        order_id: &str,
        items: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        if items.is_empty() {
            return Ok(Default::default());
        }
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT item FROM order_consumed
             WHERE order_id = ?1 AND item IN (SELECT value FROM json_each(?2))",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![order_id, serde_json::to_string(items)?],
            |r| r.get::<_, String>(0),
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// What the orders of one agent consumed (every memory; notifications
    /// not yet past `CONSUMED_DAYS`) — what a move carries.
    pub fn order_consumed_export(&self, agent_id: &str) -> Result<Vec<Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT c.order_id, c.item, c.at FROM order_consumed c
             JOIN orders o ON o.id = c.order_id
             WHERE o.agent_id = ?1 AND (c.at >= ?2 OR {}) ORDER BY c.at",
            kept_for_good("c.item")
        ))?;
        let rows = stmt.query_map(rusqlite::params![agent_id, consumed_cutoff()], |r| {
            Ok(
                json!({"order_id": r.get::<_, String>(0)?, "item": r.get::<_, String>(1)?,
                      "at": r.get::<_, String>(2)?}),
            )
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Keep what a moved agent's orders consumed on the node it left
    /// (`order_consumed_export`): only rows of the right shapes, each once —
    /// a memory whatever its age, a notification within `CONSUMED_DAYS`.
    pub fn order_consumed_adopt(&self, rows: &Value) -> Result<usize> {
        let Some(rows) = rows.as_array() else {
            return Ok(0);
        };
        let cutoff = consumed_cutoff();
        let conn = self.lock();
        let mut kept = 0;
        for row in rows {
            let (Some(order), Some(item), Some(at)) = (
                row["order_id"].as_str(),
                row["item"].as_str(),
                row["at"].as_str(),
            ) else {
                continue;
            };
            let shaped = order.starts_with("or_")
                && order.len() <= 80
                && (item.starts_with("episode:")
                    || (item.starts_with("notice:") && at >= cutoff.as_str()))
                && item.len() <= 300
                && chrono::DateTime::parse_from_rfc3339(at).is_ok();
            if shaped {
                kept += conn.execute(
                    "INSERT OR IGNORE INTO order_consumed (order_id, item, at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![order, item, at],
                )?;
            }
        }
        Ok(kept)
    }

    /// The latest slot of this kind an order fired (`<kind>@<time>`), if any.
    pub fn order_last_slot(&self, order_id: &str, kind: &str) -> Result<Option<String>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT order_slot FROM agent_tasks WHERE order_id = ?1 AND order_slot >= ?2
               AND order_slot < ?3
             ORDER BY order_slot DESC LIMIT 1",
            rusqlite::params![order_id, format!("{kind}@"), format!("{kind}A")],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// The run of an order still open (made, waiting or running) in the
    /// generation it is in (`ORDER_GEN`: since it was last switched on, on
    /// its host), if any: an order never stacks a second run behind one.
    /// One made in another generation never starts (`start_agent_task`) and
    /// doesn't count.
    pub fn order_open_run(&self, order_id: &str) -> Result<Option<AgentTaskRow>> {
        let id: Option<String> = {
            let conn = self.lock();
            conn.query_row(
                &open_runs_sql(" ORDER BY t.created_at DESC LIMIT 1"),
                [order_id],
                |r| r.get(0),
            )
            .optional()?
        };
        match id {
            Some(id) => self.agent_task(&id),
            None => Ok(None),
        }
    }

    /// Whether a notification with this origin and key exists (an
    /// escalation is raised once: raising it again would mark it unread).
    pub fn notification_exists(&self, origin: &str, dedupe_key: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT 1 FROM notifications WHERE origin = ?1 AND dedupe_key = ?2",
                [origin, dedupe_key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// New memories of a source (and kind) past a rowid, for an order's
    /// trigger: at most `limit` of live, not-private ones, each `(rowid,
    /// id)` in rowid order, and the POSITION every row up to which was
    /// looked at — at most `scan` rows past `after`, by rowid (never a scan
    /// of the whole source), but no further than the last one returned when
    /// `limit` cut the list: a row past it may match too, so a look that
    /// moves on to the position never passes a match it wasn't shown.
    /// Node-local positions: only the node that hosts the order's agent asks.
    pub fn episodes_after_rowid(
        &self,
        after: i64,
        source: &str,
        kind: Option<&str>,
        scan: usize,
        limit: usize,
    ) -> Result<(Vec<(i64, String)>, i64)> {
        let conn = self.lock();
        let last: i64 = conn.query_row(
            "SELECT COALESCE(MAX(rowid), ?1) FROM (
                 SELECT rowid FROM episodes /* all-episodes: a position, no content */
                 WHERE rowid > ?1 ORDER BY rowid LIMIT ?2)",
            rusqlite::params![after, scan as i64],
            |r| r.get(0),
        )?;
        let mut stmt = conn.prepare(
            "SELECT rowid, id FROM episodes
             WHERE rowid > ?1 AND rowid <= ?2 AND source = ?3 AND (?4 IS NULL OR kind = ?4)
               AND superseded_by IS NULL AND scope != 'private'
             ORDER BY rowid LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![after, last, source, kind, limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let found = rows.collect::<std::result::Result<Vec<(i64, String)>, _>>()?;
        let looked = match found.last() {
            Some((rowid, _)) if found.len() >= limit => *rowid,
            _ => last,
        };
        Ok((found, looked))
    }

    /// Where an episode trigger starts watching when it has no position yet:
    /// the rowid of the last episode that arrived here BEFORE `since` (the
    /// moment the order was switched on), so every one that arrived after
    /// it — before the scheduler first looked, however many came meanwhile
    /// — still counts. Looked for from the end, `batch` rowids at a time,
    /// the store lock let go between batches (a short read when the order
    /// is recent; a long backlog takes more batches, never one long hold,
    /// and nothing is skipped). 0 when every episode here arrived since.
    pub fn episodes_rowid_before(&self, since: &str, batch: usize) -> Result<i64> {
        let batch = batch.max(1) as i64;
        let mut high: i64 = {
            let conn = self.lock();
            conn.query_row(
                "SELECT COALESCE(MAX(rowid), 0) FROM episodes /* all-episodes: a position, no content */",
                [],
                |r| r.get(0),
            )?
        };
        while high > 0 {
            let low = (high - batch + 1).max(1);
            let found: Option<i64> = {
                let conn = self.lock();
                conn.query_row(
                    "SELECT MAX(rowid) FROM episodes /* all-episodes: a position, no content */
                     WHERE rowid BETWEEN ?1 AND ?2 AND ingest_time < ?3",
                    rusqlite::params![low, high, since],
                    |r| r.get(0),
                )?
            };
            if let Some(row) = found {
                return Ok(row);
            }
            high = low - 1;
            if high > 0 {
                // the store's other users go first between batches
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
        Ok(0)
    }

    /// Notifications from one origin whose key starts with `prefix`, raised
    /// (or raised again) at or after `since` and within `CONSUMED_DAYS`, that
    /// no run of this order was started with (`notice:<id>@<ts>`: a
    /// notification raised again is a new event). Oldest first, at most
    /// `limit`, as `(id, ts)`.
    pub fn notifications_unconsumed(
        &self,
        order_id: &str,
        origin: &str,
        prefix: &str,
        since: &str,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        let cutoff = consumed_cutoff();
        let from = if since > cutoff.as_str() {
            since
        } else {
            cutoff.as_str()
        };
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT n.id, n.ts FROM notifications n
             WHERE n.origin = ?1 AND substr(COALESCE(n.dedupe_key, ''), 1, length(?2)) = ?2
               AND n.ts >= ?3
               AND NOT EXISTS (SELECT 1 FROM order_consumed c
                               WHERE c.order_id = ?4 AND c.item = 'notice:' || n.id || '@' || n.ts)
             ORDER BY n.ts, n.rowid LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![origin, prefix, from, order_id, limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// The oldest consumption kept (`CONSUMED_DAYS` ago).
fn consumed_cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(CONSUMED_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn store_at(dir: &Path) -> (Store, crate::paths::Home) {
        let home = crate::paths::Home::at(dir);
        home.init().unwrap();
        (Store::open(&home.db_path()).unwrap(), home)
    }

    const NODE: &str = "nd_one";

    fn input(name: &str) -> OrderIn {
        OrderIn {
            agent_id: "ag_digest".into(),
            name: name.into(),
            objective: "Summarise what changed in the project folder.".into(),
            report: "Three lines, newest first.".into(),
            schedule: Some(json!({"kind": "daily", "at": "07:30", "tz": "UTC"})),
            trigger: None,
            procedure: None,
            needs: vec!["read".into()],
            enabled: true,
            host: Some(NODE.into()),
            based_on: None,
        }
    }

    /// The agent `ag_digest` lives on `NODE`, as the directory says.
    fn hosted(s: &Store, node: &str) {
        let agent = super::super::AgentRow {
            id: "ag_digest".into(),
            name: "Digest".into(),
            harness: "claude_code".into(),
            config: json!({}),
            secret_name: None,
            key_id: None,
            enabled: true,
            created_at: now_utc(),
            updated_at: now_utc(),
        };
        s.publish_agent(&agent, node, node, false).unwrap();
    }

    fn run<'a>(order: &'a str, slot: &'a str, consumed: &'a [String]) -> OrderTask<'a> {
        OrderTask {
            order_id: order,
            agent_id: "ag_digest",
            host: NODE,
            slot,
            request: "Summarise.",
            brief: "Summarise.",
            classes: &[],
            tainted: None,
            taint_labels: &[],
            brief_limited: None,
            brief_labels: &[],
            preset: None,
            consumed,
        }
    }

    #[test]
    fn test_an_order_needs_a_way_to_run_known_classes_and_a_host_to_be_on() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _home) = store_at(tmp.path());
        let actor = Actor::new("human:dashboard");
        let mut never = input("daily-digest");
        never.schedule = None;
        assert!(s.order_create(&actor, &never).is_err());
        let mut odd = input("daily-digest");
        odd.needs = vec!["launch".into()];
        assert!(s.order_create(&actor, &odd).is_err());
        let mut blank = input("daily-digest");
        blank.objective = "  ".into();
        assert!(s.order_create(&actor, &blank).is_err());
        let mut nowhere = input("daily-digest");
        nowhere.host = None;
        assert!(s.order_create(&actor, &nowhere).is_err(), "on needs a host");
        nowhere.enabled = false;
        let paused = s.order_create(&actor, &nowhere).unwrap();
        assert_eq!((paused.host, paused.resumed_at), (None, None));
        let made = s.order_create(&actor, &input("daily-digest")).unwrap();
        assert!(made.id.starts_with("or_"));
        assert_eq!(made.needs, ["read"]);
        assert_eq!(made.host.as_deref(), Some(NODE));
        assert_eq!(made.resumed_at.as_deref(), Some(made.created_at.as_str()));
    }

    /// A database a build of standing orders stored as v75 (before they
    /// were renumbered, after the charter stamp and the no-memory default)
    /// or as v77 (before v73's agent-task additions moved them to v78)
    /// still opens: the migrations after it run, and v78 finds its tables
    /// and columns already there and keeps what they hold.
    #[test]
    fn test_orders_an_earlier_build_stored_as_v75_or_v77_still_open() {
        for stored_as in [75, 77] {
            let tmp = tempfile::tempdir().unwrap();
            let actor = Actor::new("human:dashboard");
            let made = {
                let (s, _home) = store_at(tmp.path());
                let made = s.order_create(&actor, &input("daily-digest")).unwrap();
                s.lock()
                    .pragma_update(None, "user_version", stored_as)
                    .unwrap();
                made
            };
            let (s, _home) = store_at(tmp.path());
            let version: i64 = s
                .lock()
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, super::super::SCHEMA_VERSION, "{stored_as}");
            assert_eq!(
                s.order(&made.id).unwrap().map(|o| o.name).as_deref(),
                Some("daily-digest"),
                "{stored_as}"
            );
        }
    }

    /// ORDERS ARE OPERATIONAL STATE: they mirror to the other node, every
    /// change is journaled with its post-image, and a delete's tombstone
    /// removes the row on the other node even over an edit made there
    /// before it — while the mirror never brings it back.
    #[test]
    fn test_orders_sync_journal_and_a_delete_wins_over_an_older_edit() {
        let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ((a, home_a), (b, home_b)) = (store_at(ta.path()), store_at(tb.path()));
        let owner = Actor::new("human:dashboard");
        let made = a.order_create(&owner, &input("daily-digest")).unwrap();
        // the mirror carries it to b, where it runs and since when included
        b.apply_operational(&home_b, &a.export_operational(&home_a).unwrap())
            .unwrap();
        assert_eq!(b.order(&made.id).unwrap().as_ref(), Some(&made));
        // journaled with its post-image
        let journal = a.journal_export(0, 100).unwrap();
        let created = journal["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entity_kind"] == "order" && e["op"] == "create")
            .expect("a create entry");
        let post: Value = serde_json::from_str(created["post_image"].as_str().unwrap()).unwrap();
        assert_eq!(post["objective"], made.objective);
        // b edits it (older), then a deletes it (newer)
        let mut edit = input("daily-digest");
        edit.report = "Five lines.".into();
        let edited = b.order_update(&owner, &made.id, &edit).unwrap();
        assert_eq!(
            edited.resumed_at, made.resumed_at,
            "an edit keeps it running"
        );
        std::thread::sleep(std::time::Duration::from_millis(1100));
        a.order_delete(&owner, &made.id).unwrap();
        assert!(a.order(&made.id).unwrap().is_none());
        // the tombstone reaches b and wins over b's older edit
        let page = a.journal_export(0, 100).unwrap();
        b.apply_journal(&Actor::new("peer:a"), &page).unwrap();
        assert!(
            b.order(&made.id).unwrap().is_none(),
            "the delete is newer than b's edit ({})",
            edited.updated_at
        );
        // and b's mirror (had it kept the row) never brings it back to a
        let mut stale = b.export_operational(&home_b).unwrap();
        stale["orders"] = json!([serde_json::to_value(row_json(&edited)).unwrap()]);
        a.apply_operational(&home_a, &stale).unwrap();
        assert!(a.order(&made.id).unwrap().is_none(), "no resurrection");
        // an edit NEWER than a tombstone survives it (multi-master)
        let later = a.order_create(&owner, &input("weekly-summary")).unwrap();
        b.apply_operational(&home_b, &a.export_operational(&home_a).unwrap())
            .unwrap();
        a.order_delete(&owner, &later.id).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let mut kept = input("weekly-summary");
        kept.report = "Edited after the delete.".into();
        b.order_update(&owner, &later.id, &kept).unwrap();
        b.apply_journal(&Actor::new("peer:a"), &a.journal_export(0, 200).unwrap())
            .unwrap();
        assert!(
            b.order(&later.id).unwrap().is_some(),
            "a newer edit survives an older tombstone"
        );
    }

    /// The row as the mirror sends it.
    fn row_json(order: &OrderRow) -> Value {
        json!({
            "id": order.id, "agent_id": order.agent_id, "name": order.name,
            "objective": order.objective, "report": order.report,
            "schedule": order.schedule.as_ref().map(|s| s.to_string()),
            "trigger": order.trigger.as_ref().map(|s| s.to_string()),
            "procedure": order.procedure.as_ref().map(|s| s.to_string()),
            "needs": json!(order.needs).to_string(), "enabled": order.enabled as i64,
            "created_at": order.created_at, "updated_at": order.updated_at,
            "host": order.host, "resumed_at": order.resumed_at,
        })
    }

    /// ONE RUN PER SLOT, ONLY WHERE THE ORDER STANDS: the task id is the
    /// order's, the kind's and the time's, so a second firing makes no
    /// second row; and no run is made for a node that isn't the order's
    /// host, nor where the directory doesn't name it, nor while it is off.
    /// Each run of an order carries its checks as the order holds them when
    /// the run is made (v82); a fix run, which mends the procedure, doesn't.
    #[test]
    fn test_a_run_carries_its_orders_checks_as_they_were() {
        use crate::recipe::Check;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        hosted(&s, NODE);
        let first_checks = vec![Check::File {
            path: "digest.md".into(),
            any_age: false,
        }];
        s.set_order_checks(&owner, &order.id, None, &first_checks)
            .unwrap();
        let slot = order_slot("scheduled", "2026-11-15T07:30:00Z");
        let run1 = s
            .create_order_task(&owner, &run(&order.id, &slot, &[]))
            .unwrap()
            .expect("made");
        s.set_agent_task_status(&owner, &run1.id, "done", Some("ok"), None, None)
            .unwrap();
        s.set_order_checks(&owner, &order.id, None, &[]).unwrap();
        let fix = order_slot("fix", "2026-11-15T07:31:00Z");
        s.set_order_checks(&owner, &order.id, None, &first_checks)
            .unwrap();
        let mended = s
            .create_order_task(&owner, &run(&order.id, &fix, &[]))
            .unwrap()
            .expect("made");
        assert_eq!(s.task_checks(&run1.id).unwrap().checks, first_checks);
        assert!(s.task_checks(&mended.id).unwrap().checks.is_empty());
    }

    #[test]
    fn test_one_run_per_slot_only_where_the_order_stands() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        let slot = order_slot("scheduled", "2026-11-15T07:30:00Z");
        // the directory names no host yet
        assert!(s
            .create_order_task(&owner, &run(&order.id, &slot, &[]))
            .unwrap()
            .is_none());
        hosted(&s, NODE);
        let first = s
            .create_order_task(&owner, &run(&order.id, &slot, &[]))
            .unwrap()
            .expect("made");
        assert!(s
            .create_order_task(&owner, &run(&order.id, &slot, &[]))
            .unwrap()
            .is_none());
        assert_eq!(first.id, order_task_id(&order.id, &slot));
        // another node: not its host
        let mut elsewhere = run(&order.id, &slot, &[]);
        elsewhere.host = "nd_other";
        elsewhere.slot = "scheduled@2026-11-16T07:30:00Z";
        assert!(s.create_order_task(&owner, &elsewhere).unwrap().is_none());
        assert_eq!(s.order_runs(&order.id, 10).unwrap().len(), 1);
        assert_eq!(
            s.order_last_slot(&order.id, "scheduled")
                .unwrap()
                .as_deref(),
            Some(slot.as_str())
        );
        assert_eq!(s.order_last_slot(&order.id, "trigger").unwrap(), None);
        // switched off: its unstarted run is cancelled and none is made
        let mut off = input("daily-digest");
        off.enabled = false;
        s.order_update(&owner, &order.id, &off).unwrap();
        assert_eq!(
            s.agent_task(&first.id).unwrap().unwrap().status,
            "cancelled"
        );
        assert!(s
            .create_order_task(&owner, &run(&order.id, "now@2026-11-17T00:00:00Z", &[]))
            .unwrap()
            .is_none());
        assert!(s.order_open_run(&order.id).unwrap().is_none());
    }

    /// NEVER A SECOND RUN BEHIND AN OPEN ONE, OF ANY KIND: while a run of an
    /// order is made, waiting or running, no other run of it is made — a
    /// scheduled one, a trigger's, the owner's "run now", "inputs changed",
    /// a fix — whatever the caller looked at before; once it ends, one is.
    #[test]
    fn test_no_run_of_any_kind_is_made_behind_an_open_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        let first = s
            .create_order_task(
                &owner,
                &run(&order.id, "scheduled@2026-11-15T07:30:00Z", &[]),
            )
            .unwrap()
            .expect("made");
        let others = [
            "trigger@2026-11-15T07:31:00Z",
            "now@2026-11-15T07:32:00Z",
            "inputs@2026-11-15T07:33:00Z",
            "fix@2026-11-15T07:34:00Z",
        ];
        for status in ["proposed", "queued", "running"] {
            if status != "proposed" {
                s.set_agent_task_status(&owner, &first.id, status, None, None, None)
                    .unwrap();
            }
            for slot in others {
                assert!(
                    s.create_order_task(&owner, &run(&order.id, slot, &[]))
                        .unwrap()
                        .is_none(),
                    "{slot} beside a {status} run"
                );
            }
        }
        assert_eq!(s.order_runs(&order.id, 10).unwrap().len(), 1);
        s.set_agent_task_status(&owner, &first.id, "done", None, None, None)
            .unwrap();
        assert!(s
            .create_order_task(&owner, &run(&order.id, others[1], &[]))
            .unwrap()
            .is_some());
    }

    /// A RUN THAT ARRIVED BESIDE AN OPEN ONE NEVER STARTS: a run another node
    /// made (from its own, older view) arrives queued while a run made here
    /// is open; the host starts one of them and cancels the other, whichever
    /// it tries first — and starts the remaining one once nothing else is
    /// open.
    #[test]
    fn test_a_run_from_another_node_never_starts_beside_an_open_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        let here = s
            .create_order_task(
                &owner,
                &run(&order.id, "scheduled@2026-11-15T07:30:00Z", &[]),
            )
            .unwrap()
            .unwrap();
        s.set_agent_task_status(&owner, &here.id, "queued", None, None, None)
            .unwrap();
        // the same order's "run now", made on another node, arrives
        let arrive = |slot: &str| {
            let mut copy = s.agents_sync_export("").unwrap()["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == json!(here.id))
                .unwrap()
                .clone();
            let id = order_task_id(&order.id, slot);
            copy["id"] = json!(id);
            copy["order_slot"] = json!(slot);
            copy["status"] = json!("queued");
            s.agents_sync_apply(&json!({ "tasks": [copy] })).unwrap();
            id
        };
        let start = |id: &str| {
            s.start_agent_task(&owner, id, NODE, NODE, false, "claude_code")
                .unwrap()
        };
        let from_there = arrive("now@2026-11-15T07:31:00Z");
        assert_eq!(s.agent_task(&from_there).unwrap().unwrap().status, "queued");
        // both queued: the first tried is cancelled, the other runs
        assert!(
            matches!(start(&from_there), super::super::TaskStart::Cancelled(_)),
            "it waits behind nothing"
        );
        assert!(matches!(
            start(&here.id),
            super::super::TaskStart::Started(_)
        ));
        // one arriving while a run is under way never starts
        let later = arrive("now@2026-11-15T07:32:00Z");
        assert!(matches!(
            start(&later),
            super::super::TaskStart::Cancelled(_)
        ));
        assert_eq!(s.agent_task(&later).unwrap().unwrap().status, "cancelled");
        // once it ended, one that arrives starts
        s.set_agent_task_status(&owner, &here.id, "done", None, None, None)
            .unwrap();
        let after = arrive("now@2026-11-15T07:33:00Z");
        assert!(matches!(start(&after), super::super::TaskStart::Started(_)));
    }

    /// AN EDIT NEVER WRITES OVER A PEER'S CHANGE UNDER THE SAME STAMP: the
    /// owner's edit is made from the order as read; a peer's change carrying
    /// the same stamp lands before it is written (the mirror settles the tie
    /// to the greater copy). The edit is refused and the peer's change stays.
    #[test]
    fn test_an_edit_never_writes_over_a_peer_change_under_the_same_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, home) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        let looked = s.order(&order.id).unwrap().unwrap();
        let mut stale = input("daily-digest");
        stale.report = "Five lines.".into();
        stale.based_on = Some(looked.clone());
        // the peer's copy: another objective, the same stamp
        let mut row = s.export_operational(&home).unwrap()["orders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == json!(order.id))
            .unwrap()
            .clone();
        let theirs = "Weekly: summarise the week.";
        row["objective"] = json!(theirs);
        s.apply_operational(&home, &json!({ "orders": [row] }))
            .unwrap();
        let held = s.order(&order.id).unwrap().unwrap();
        assert_eq!(held.updated_at, looked.updated_at, "the same stamp");
        assert_eq!(held.objective, theirs, "the peer's copy took the tie");
        assert!(s.order_update(&owner, &order.id, &stale).is_err());
        let held = s.order(&order.id).unwrap().unwrap();
        assert_eq!(held.objective, theirs, "never written over");
        assert_eq!(held.report, looked.report);
        // from a fresh look it goes through
        stale.based_on = Some(held.clone());
        stale.objective = theirs.into();
        let saved = s.order_update(&owner, &order.id, &stale).unwrap();
        assert_eq!(
            (saved.objective.as_str(), saved.report.as_str()),
            (theirs, "Five lines.")
        );
    }

    /// A TASK STARTS ONLY WHERE ITS AGENT LIVES, standing order or not: once
    /// the directory here says the agent is leaving (a move marks it so
    /// before checking that nothing of it runs) or lives on another node, an
    /// ordinary queued task of it doesn't start here and stays queued — it
    /// follows the agent.
    #[test]
    fn test_an_ordinary_task_never_starts_where_its_agent_is_leaving() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let queued = || {
            let task = s
                .create_agent_task(&owner, None, Some("ag_digest"), "r", "b", &[], None, false)
                .unwrap();
            s.set_agent_task_status(&owner, &task.id, "queued", None, None, None)
                .unwrap();
            task.id
        };
        let agent = s.agent_directory().unwrap().remove(0).0;
        let start = |id: &str| {
            s.start_agent_task(&owner, id, NODE, NODE, false, "claude_code")
                .unwrap()
        };
        // named here: it starts
        let first = queued();
        assert!(matches!(start(&first), super::super::TaskStart::Started(_)));
        // leaving: it doesn't
        assert!(s
            .publish_agent_here(&agent, NODE, NODE, true, false)
            .unwrap());
        let second = queued();
        assert!(matches!(start(&second), super::super::TaskStart::NotHere));
        assert_eq!(s.agent_task(&second).unwrap().unwrap().status, "queued");
        // named for another node: it doesn't either
        s.publish_agent(&agent, "nd_other", "nd_other", false)
            .unwrap();
        assert!(matches!(start(&second), super::super::TaskStart::NotHere));
        assert_eq!(s.agent_task(&second).unwrap().unwrap().status, "queued");
    }

    /// A RETURN TO A HOST IS A NEW GENERATION: an order resumed on one node,
    /// then another, then the first again — all within one second — is in
    /// a generation of its own each time, so a queued copy of a run the
    /// first generation made (arriving late, its stamp a faster peer's)
    /// neither starts nor counts as the order's open run.
    #[test]
    fn test_a_return_to_a_host_never_reuses_an_earlier_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let switch = |id: &str, host: &str, on: bool| {
            let mut change = input("daily-digest");
            change.enabled = on;
            change.host = Some(host.into());
            s.order_update(&owner, id, &change).unwrap()
        };
        // the whole round inside one second (tried again when it isn't)
        for _ in 0..5 {
            let second = now_utc();
            while now_utc() == second {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let made = s.order_create(&owner, &input("daily-digest")).unwrap();
            let slot = order_slot("scheduled", "2026-11-15T07:30:00Z");
            let first = s
                .create_order_task(&owner, &run(&made.id, &slot, &[]))
                .unwrap()
                .unwrap();
            s.set_agent_task_status(&owner, &first.id, "queued", None, None, None)
                .unwrap();
            let copy = s.agents_sync_export("").unwrap()["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == json!(first.id))
                .unwrap()
                .clone();
            switch(&made.id, NODE, false);
            switch(&made.id, "nd_two", true);
            switch(&made.id, "nd_two", false);
            let back = switch(&made.id, NODE, true);
            if now_utc() != made.resumed_at.clone().unwrap() {
                continue;
            }
            assert_ne!(back.resumed_at, made.resumed_at, "a generation of its own");
            // the first generation's queued copy arrives late: the run was
            // cancelled here when the order went off, and stays so (an
            // ended task stays ended, `agents_sync_apply`)
            let mut late = copy;
            late["updated_at"] = json!("2099-01-01T00:00:00Z");
            s.agents_sync_apply(&json!({ "tasks": [late.clone()] }))
                .unwrap();
            assert_eq!(
                s.agent_task(&first.id).unwrap().unwrap().status,
                "cancelled"
            );
            assert!(s.order_open_run(&made.id).unwrap().is_none());
            // where the copy is new (a node that never held the run), it
            // lands queued, yet neither counts as open nor starts
            s.lock()
                .execute("DELETE FROM agent_tasks WHERE id = ?1", [&first.id])
                .unwrap();
            s.agents_sync_apply(&json!({ "tasks": [late] })).unwrap();
            assert_eq!(s.agent_task(&first.id).unwrap().unwrap().status, "queued");
            assert!(s.order_open_run(&made.id).unwrap().is_none());
            let start = s
                .start_agent_task(&owner, &first.id, NODE, NODE, false, "claude_code")
                .unwrap();
            assert!(
                matches!(start, super::super::TaskStart::Cancelled(_)),
                "{start:?}"
            );
            return;
        }
        panic!("the round never fit inside one second");
    }

    /// A HOST WHOSE CLOCK RAN AHEAD NEVER HOLDS ANOTHER'S SCHEDULE BACK: an
    /// order switched on by a node whose clock is a day ahead (its stamps as
    /// they reach this node) is resumed here: it runs from this node's now,
    /// in a generation of its own — never from the other node's future stamp,
    /// which would hold its schedule back a day.
    #[test]
    fn test_a_resume_after_a_host_whose_clock_ran_ahead_starts_now() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, "nd_two");
        let made = s.order_create(&owner, &input("daily-digest")).unwrap();
        let ahead = (chrono::Utc::now() + chrono::Duration::days(1))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        s.lock()
            .execute(
                "UPDATE orders SET host = 'nd_ahead', resumed_at = ?2, updated_at = ?2,
                     enabled = 0 WHERE id = ?1",
                [made.id.as_str(), ahead.as_str()],
            )
            .unwrap();
        let mut on = input("daily-digest");
        on.host = Some("nd_two".into());
        let resumed = s.order_update(&owner, &made.id, &on).unwrap();
        let since = resumed.resumed_at.clone().unwrap();
        let later = (chrono::Utc::now() + chrono::Duration::seconds(5))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        assert!(since <= later, "{since} is past this node's clock");
        assert_ne!(
            order_gen(resumed.host.as_deref(), Some(&since)),
            order_gen(Some("nd_ahead"), Some(&ahead))
        );
        // switched off and on again here within the second: a generation
        // of its own still
        on.enabled = false;
        s.order_update(&owner, &made.id, &on).unwrap();
        on.enabled = true;
        let again = s.order_update(&owner, &made.id, &on).unwrap();
        assert!(again.resumed_at.clone().unwrap() > since);
    }

    /// A MOVE'S PAUSE: every order of the agent switched off and its runs
    /// that haven't started cancelled, in one step — refused while a task
    /// of it runs on the node it leaves (that run finishes there first).
    #[test]
    fn test_a_moves_pause_switches_off_and_cancels_in_one_step() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = store_at(tmp.path());
        let owner = Actor::new("human:dashboard");
        hosted(&s, NODE);
        let order = s.order_create(&owner, &input("daily-digest")).unwrap();
        let queued = s
            .create_order_task(&owner, &run(&order.id, "now@2026-11-15T00:00:00Z", &[]))
            .unwrap()
            .unwrap();
        let running = s
            .create_agent_task(&owner, None, Some("ag_digest"), "r", "b", &[], None, false)
            .unwrap();
        s.set_agent_task_status(&owner, &running.id, "running", None, None, None)
            .unwrap();
        let why = "its agent is moving to another node";
        assert!(s
            .pause_agent_orders(&owner, "ag_digest", true, why)
            .is_err());
        assert!(
            s.order(&order.id).unwrap().unwrap().enabled,
            "nothing changed"
        );
        s.set_agent_task_status(&owner, &running.id, "done", None, None, None)
            .unwrap();
        assert_eq!(
            s.pause_agent_orders(&owner, "ag_digest", true, why)
                .unwrap(),
            1
        );
        let paused = s.order(&order.id).unwrap().unwrap();
        assert!(!paused.enabled);
        assert!(paused.updated_at > order.updated_at, "the pause syncs");
        let cancelled = s.agent_task(&queued.id).unwrap().unwrap();
        assert_eq!(cancelled.status, "cancelled");
        assert_eq!(cancelled.error.as_deref(), Some(why));
        // journaled
        let journal = s.journal_export(0, 200).unwrap();
        assert!(journal["entries"].as_array().unwrap().iter().any(|e| {
            e["entity_kind"] == "order"
                && e["entity_id"] == json!(order.id)
                && e["post_image"]
                    .as_str()
                    .and_then(|p| serde_json::from_str::<Value>(p).ok())
                    .is_some_and(|p| p["enabled"] == json!(0))
        }));
    }

    /// WHAT A TRIGGER CONSUMED IS KEPT PER ORDER, NOT PER RECENT RUN: it is
    /// written with the run, found however many runs came after, carried by
    /// a move (export, then adopt on the other node), and a notification
    /// raised again is a new event.
    #[test]
    fn test_what_a_trigger_consumed_is_kept_per_order_and_carried() {
        let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ((a, _), (b, _)) = (store_at(ta.path()), store_at(tb.path()));
        let owner = Actor::new("human:dashboard");
        hosted(&a, NODE);
        let order = a.order_create(&owner, &input("daily-digest")).unwrap();
        let first = vec!["episode:ep_first".to_string()];
        let slot = order_slot("trigger", "2026-11-01T00:00:00Z");
        let made = a
            .create_order_task(&owner, &run(&order.id, &slot, &first))
            .unwrap()
            .unwrap();
        a.set_agent_task_status(&owner, &made.id, "done", None, None, None)
            .unwrap();
        for n in 0..150 {
            let slot = order_slot(
                "trigger",
                &format!("2026-11-02T00:{:02}:{:02}Z", n / 60, n % 60),
            );
            let task = a
                .create_order_task(&owner, &run(&order.id, &slot, &[format!("episode:ep_{n}")]))
                .unwrap()
                .unwrap();
            a.set_agent_task_status(&owner, &task.id, "done", None, None, None)
                .unwrap();
        }
        let asked = vec!["episode:ep_first".to_string(), "episode:ep_new".to_string()];
        let found = a.order_consumed_among(&order.id, &asked).unwrap();
        assert!(
            found.contains("episode:ep_first"),
            "past any number of runs"
        );
        assert!(!found.contains("episode:ep_new"));
        // carried to another node
        let carried = a.order_consumed_export("ag_digest").unwrap();
        assert_eq!(carried.len(), 151);
        assert_eq!(b.order_consumed_adopt(&json!(carried)).unwrap(), 151);
        assert!(b
            .order_consumed_among(&order.id, &asked)
            .unwrap()
            .contains("episode:ep_first"));
        // malformed rows are left out
        assert_eq!(
            b.order_consumed_adopt(&json!([{"order_id": "x", "item": "y", "at": "z"}]))
                .unwrap(),
            0
        );
    }

    /// A MEMORY A TRIGGER CONSUMED IS KEPT FOR GOOD: an episode trigger looks
    /// at every memory that arrives, however old, so one consumed longer ago
    /// than `CONSUMED_DAYS` stays consumed — through the pruning each new run
    /// does, and through a move. A notification that old is let go (none
    /// that old is looked at).
    #[test]
    fn test_a_consumed_memory_is_kept_past_the_notifications_window() {
        let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ((a, _), (b, _)) = (store_at(ta.path()), store_at(tb.path()));
        let owner = Actor::new("human:dashboard");
        hosted(&a, NODE);
        let order = a.order_create(&owner, &input("daily-digest")).unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::days(CONSUMED_DAYS + 1))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        a.lock()
            .execute(
                "INSERT INTO order_consumed (order_id, item, at)
                 VALUES (?1, 'episode:ep_old', ?2), (?1, 'notice:nf_old@2026-01-01T00:00:00Z', ?2)",
                rusqlite::params![order.id, old],
            )
            .unwrap();
        // a new run prunes what is past the window
        let slot = order_slot("trigger", "2026-11-01T00:00:00Z");
        a.create_order_task(&owner, &run(&order.id, &slot, &["episode:ep_new".into()]))
            .unwrap()
            .unwrap();
        let asked = vec![
            "episode:ep_old".to_string(),
            "notice:nf_old@2026-01-01T00:00:00Z".to_string(),
        ];
        let found = a.order_consumed_among(&order.id, &asked).unwrap();
        assert!(found.contains("episode:ep_old"), "the memory stays");
        assert!(!found.contains(&asked[1]), "the notification goes");
        // and a move carries it, however old
        let carried = a.order_consumed_export("ag_digest").unwrap();
        assert!(carried.iter().any(|c| c["item"] == "episode:ep_old"));
        b.order_consumed_adopt(&json!(carried)).unwrap();
        assert!(b
            .order_consumed_among(&order.id, &asked)
            .unwrap()
            .contains("episode:ep_old"));
        assert_eq!(
            b.order_consumed_adopt(&json!([{"order_id": order.id, "item": asked[1], "at": old}]))
                .unwrap(),
            0,
            "a notification that old isn't taken"
        );
    }

    /// AN EPISODE TRIGGER'S START SKIPS NOTHING THAT ARRIVED SINCE: one
    /// matching memory arrives after the order took effect, then many more
    /// before the scheduler first looks — more than one batch of the look
    /// back. The start is still the last row before the order took effect,
    /// so the matching memory is ahead of it.
    #[test]
    fn test_a_triggers_start_holds_every_arrival_since() {
        use crate::ingest::{EpisodeDraft, IngestBatch};
        use crate::time::{EventTime, TimeUncertainty};
        let tmp = tempfile::tempdir().unwrap();
        let (s, home) = store_at(tmp.path());
        let land = |source: &str, n: usize| {
            let episodes = (0..n)
                .map(|i| EpisodeDraft {
                    source: source.into(),
                    source_ref: format!("{source}:{i}"),
                    kind: "entry".into(),
                    title: format!("{source} {i}"),
                    body: "words".into(),
                    event_time: EventTime::parse_rfc3339(
                        "2026-11-15T09:00:00Z",
                        TimeUncertainty::Exact,
                    )
                    .unwrap(),
                    trust: "self".into(),
                    scope: Some("personal".into()),
                    entities: vec![],
                    edges: vec![],
                })
                .collect();
            s.apply_batch(
                &home,
                &IngestBatch {
                    actor: "human:test".into(),
                    session_id: None,
                    episodes,
                },
            )
            .unwrap();
        };
        land("before", 5);
        {
            let conn = s.lock();
            conn.execute(
                "UPDATE episodes SET ingest_time = '2026-11-01T00:00:00Z' /* all-episodes: test setup */",
                [],
            )
            .unwrap();
        }
        let last_before: i64 = s
            .lock()
            .query_row(
                "SELECT MAX(rowid) FROM episodes /* all-episodes: test */",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // the order took effect; then one match, then a flood
        land("journal", 1);
        land("flood", 40);
        {
            let conn = s.lock();
            conn.execute(
                "UPDATE episodes SET ingest_time = '2026-11-15T00:00:00Z'
                 WHERE rowid > ?1 /* all-episodes: test setup */",
                [last_before],
            )
            .unwrap();
        }
        let start = s.episodes_rowid_before("2026-11-10T00:00:00Z", 10).unwrap();
        assert_eq!(start, last_before);
        let (ids, _) = s
            .episodes_after_rowid(start, "journal", None, 1000, 10)
            .unwrap();
        assert_eq!(ids.len(), 1, "the matching memory is ahead of the start");
        // every episode arrived since: from the very beginning
        assert_eq!(
            s.episodes_rowid_before("2026-10-01T00:00:00Z", 10).unwrap(),
            0
        );
    }
}
