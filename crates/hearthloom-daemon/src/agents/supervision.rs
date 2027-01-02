//! SUPERVISION in the daemon (v80; core `store/supervision.rs` stores).
//! The owner's view over every agent, and the switch that stops one.
//!
//! - THE STOP SWITCH (`stop`, `start`): the owner's alone (`require_owner`;
//!   a stop never needs more — the vault may stay shut — a start needs the
//!   vault open, like the rest of how agents are set up). Stopping, in one
//!   store operation: every task of the agent that hasn't ended is cancelled
//!   (a running one's bridge sees it within seconds and kills its process —
//!   a procedure's whole process group), the approvals waiting on them are
//!   denied, and its standing orders are paused. From then nothing of it
//!   starts: `start_agent_task` cancels a task of a stopped agent, its
//!   orders make no run (`ORDER_STANDS`), Ask never picks it (a request that
//!   names it is refused, saying so), `dispatch` refuses it before any
//!   policy, an approval of its work is refused, its key is refused at the
//!   door (`key_access` — never revoked), and messages to it wait in its
//!   inbox. The stop syncs on the agents leg by its own stamp; the node
//!   that hosts the agent ends what is still open there on its next tick
//!   and pauses its orders still on (`enforce`). Claude Code's runs, like
//!   procedures, lead a process session of their own, so a stop ends every
//!   process they started; a request to Hermes or OpenClaw is dropped
//!   (`while_running`), and what a turn they already have can't be ended
//!   from here is said (`harness_reach`). A node that doesn't publish `roles.agent_stop` (an older
//!   build) is never handed the agent (`move_refusal`), and the roster says
//!   when one hosts it.
//! - THE ROSTER (`roster`): one card per agent, wherever it lives, built in
//!   one pass — a few reads for all agents (the pending approvals, the
//!   orders, the boards, the directory and node list) and, per agent, only
//!   index searches (every running task and a page of the waiting ones with
//!   their count, its last report, its unread count, its spend, its month).
//!   How an agent is set up — charter and spend, this month's runs and what
//!   they cost (`month`: by how they ended, the share that needed the
//!   owner's OK, priced and subscription-estimated spend from the one
//!   function its budget's alert counts by), clearance, boards, envelope —
//!   shows only with the viewer's vault open, as on the rest of the Agents
//!   page; private reports and tasks born of a vault-open ask only then too.
//!   An agent hosted elsewhere shows its envelope as its host last said
//!   (`refresh_envelopes`, published in the node list).
//! - THE DIGEST (`digest`): what moved, what's stuck, what needs the owner,
//!   since the owner last looked — a mark kept node-local per viewer (the
//!   per-viewer vault's name for it, `viewer_name`). Counts are every item;
//!   what moved — decided by when THIS node saw a run finish or a thread
//!   settle (`moved_at`, core `MOVED_AT_DDL`), never the event time the
//!   sending node stamped — comes a page at a time (`moved_page`), and
//!   "I've looked" moves the mark past that page only. Every line goes through the vault
//!   rules: a locked viewer sees no private memory, no task of a vault-open
//!   ask, no vaulted board, no board entry carrying what the vault now holds
//!   (`shown_while_locked`) and no spend — never a count of what was left
//!   out.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, Utc};
use hearthloom_core::store::{Actor, AgentRow, AgentTaskRow, StopOutcome};
use serde_json::{json, Value};

use super::orders::{Host, Hosts};
use crate::AppState;

/// The roles flag a node publishes when it keeps the owner's stop switch
/// (v80): it refuses a stopped agent's key and starts nothing of it. An
/// older build reads no stop — the agent would run there while stopped — so
/// an agent is never moved to one (`move_refusal`), and the roster says so
/// of an agent one hosts.
pub const STOP_ROLE: &str = "agent_stop";

/// How long a queued task may wait with no reason given before the digest
/// calls it stuck (its host isn't taking it).
const QUEUED_TOO_LONG_MINS: i64 = 60;

/// Where "since you last looked" starts for a viewer with no mark yet.
const FIRST_LOOK_HOURS: i64 = 24;

/// The default reason a stop gives.
const DEFAULT_WHY: &str = "stopped by you";

/// STOP AN AGENT (the caller checked the owner). Everything of it that
/// hasn't ended ends, its orders pause, nothing of it starts again until
/// `start`. The callback tokens of its running tasks are taken back at
/// once, so a harness that asks again is refused before its process ends.
pub fn stop(state: &AppState, agent: &AgentRow, why: &str, actor: &Actor) -> Result<StopOutcome> {
    let why = if why.trim().is_empty() {
        DEFAULT_WHY
    } else {
        why
    };
    let outcome = state.store.agent_stop_set(actor, &agent.id, true, why)?;
    for task in &outcome.running {
        super::revoke_tokens(task);
    }
    super::kick();
    crate::bus::touch(state, "operational.changed");
    Ok(outcome)
}

/// What a stop can't end for an agent of this harness: a harness Hearthloom
/// can't see inside runs a turn on its own once it has it. Hermes: its
/// connection is closed (`while_running`) and the hook refuses what it
/// still asks, but whether it ends the turn is Hermes's. OpenClaw: a sent
/// turn runs there until OpenClaw ends it; its report is refused. None for
/// Claude Code and procedures, whose processes — and every process they
/// started — the daemon ends itself.
pub fn harness_reach(agent: &AgentRow) -> Option<&'static str> {
    super::harness_of(agent).and_then(|h| h.stop_reach)
}

/// What this stop couldn't end itself: Some(why) when a run of the agent
/// on a harness Hearthloom can't see inside was running (not a procedure,
/// which the daemon runs).
pub fn beyond_reach(state: &AppState, agent: &AgentRow, outcome: &StopOutcome) -> Option<String> {
    let reach = harness_reach(agent)?;
    let handed = outcome.running.iter().any(|id| {
        // a task that can't be read counts as handed over
        match state.store.agent_task(id) {
            Ok(Some(t)) => t.preset.as_deref() != Some(hearthloom_core::store::PRESET_PROCEDURE),
            _ => true,
        }
    });
    handed.then(|| reach.to_string())
}

/// START A STOPPED AGENT AGAIN (the caller checked the owner and the
/// vault). Its standing orders stay paused until the owner resumes them.
pub fn start(state: &AppState, agent: &AgentRow, actor: &Actor) -> Result<StopOutcome> {
    if !state.store.agent_stopped(&agent.id) {
        return Err(anyhow!("{} isn't stopped", agent.name));
    }
    let outcome = state.store.agent_stop_set(actor, &agent.id, false, "")?;
    super::kick();
    crate::bus::touch(state, "operational.changed");
    Ok(outcome)
}

/// THE HOST'S SIDE: a stop that arrived by sync ends what is still open of
/// the agents this node hosts and pauses their standing orders still on —
/// one made here that the stopping node never held too (the runner's tick,
/// after the agents leg applied) — and takes back every callback token a
/// run of a stopped agent holds here, its task's row ended or not
/// (`revoke_tokens_of_agents`). Cheap when nothing is stopped: one look at
/// the governance rows.
pub fn enforce(state: &AppState) {
    let Ok(stopped) = state.store.agents_stopped() else {
        return;
    };
    if stopped.is_empty() {
        return;
    }
    // every token a run of a stopped agent holds here goes, also when its
    // task arrived already cancelled (the stopping node's copy, synced with
    // the stop) and so is nothing left to end below
    super::revoke_tokens_of_agents(state, &stopped);
    let hosted: Vec<String> = state
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.id)
        .filter(|id| stopped.contains(id))
        .collect();
    if hosted.is_empty() {
        return;
    }
    if let Ok(ended) = state
        .store
        .agent_stop_enforce(&Actor::new("system:supervision"), &hosted)
    {
        for task in &ended.running {
            super::revoke_tokens(task);
        }
        if !ended.cancelled.is_empty() || ended.orders_paused > 0 {
            crate::bus::touch(state, "operational.changed");
        }
    }
}

/// An agent by its id, or by a name only one agent has (here or on another
/// of the owner's nodes).
pub fn find(state: &AppState, wanted: &str) -> Result<AgentRow> {
    find_in(&super::all_agents(state), wanted)
}

/// `find` among agents already read (`all_agents`).
pub(crate) fn find_in(agents: &[(AgentRow, String)], wanted: &str) -> Result<AgentRow> {
    let wanted = wanted.trim();
    if let Some((a, _)) = agents.iter().find(|(a, _)| a.id == wanted) {
        return Ok(a.clone());
    }
    let named: Vec<&AgentRow> = agents
        .iter()
        .map(|(a, _)| a)
        .filter(|a| a.name.eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [one] => Ok((*one).clone()),
        _ => Err(anyhow!(
            "no such agent (give its id, or a name only one agent has)"
        )),
    }
}

/// A stopped agent's stop as its card shows it — with what a stop can't end
/// on its harness (`harness_reach`); null when it isn't stopped.
fn stop_json(state: &AppState, agent: &AgentRow) -> Value {
    let reach = harness_reach(agent);
    match state.store.agent_stop(&agent.id) {
        Ok(Some(stop)) if stop.stopped => json!({
            "why": stop.why, "by": stop.by, "at": stop.at, "reach": reach,
        }),
        Ok(_) => Value::Null,
        // fails closed, as the store reads it
        Err(_) => json!({"why": "its stop couldn't be read", "by": "", "at": "", "reach": reach}),
    }
}

fn task_line(task: &AgentTaskRow) -> Value {
    json!({
        "id": task.id,
        "status": task.status,
        "request": task.request.chars().take(160).collect::<String>(),
        "waiting": task.error.as_deref().filter(|e| e.starts_with("waiting"))
            .map(|e| e.trim_start_matches("waiting: ").chars().take(240).collect::<String>()),
        "order": task.order_id,
        "created_at": task.created_at,
        "updated_at": task.updated_at,
    })
}

/// Where an agent lives, as one look sees it.
fn host_json(state: &AppState, host: &Host, knowing: &std::collections::HashSet<String>) -> Value {
    let me = super::node_id(state);
    match host {
        Host::Here(_) | Host::Disabled(_) => json!({
            "node_id": me, "node": super::node_name(state), "here": true, "live": true,
            "knows_stop": true, "moving": false,
        }),
        Host::Leaving(_) => json!({
            "node_id": me, "node": super::node_name(state), "here": true, "live": true,
            "knows_stop": true, "moving": true,
        }),
        Host::Elsewhere {
            node_id,
            node,
            alive,
            ..
        } => json!({
            "node_id": node_id, "node": node, "here": false, "live": alive,
            "knows_stop": knowing.contains(node_id), "moving": false,
        }),
        Host::Gone => json!({"node_id": null, "node": "", "here": false, "live": false,
                             "knows_stop": false, "moving": false}),
    }
}

/// A Claude Code agent's envelope as the roster shows it: its network, and
/// whether this machine holds it (sandbox, writes and network all held).
/// Node-local: only for an agent configured here.
fn envelope_summary(state: &AppState, agent: &AgentRow) -> Value {
    let view = super::envelope::view(state, agent);
    let e = &view["enforcement"];
    let held =
        e["sandbox"] == json!(true) && e["writes"] == json!(true) && e["network"] == json!(true);
    json!({
        "network": view["envelope"]["network"],
        "hosts": view["envelope"]["hosts"],
        "set": view["set"],
        "enforced": held,
        "notes": e["notes"],
    })
}

/// Where this node keeps what it says of its agents' envelopes (node-local:
/// `consolidation_state`).
const ENVELOPES_KEY: &str = "supervision.envelopes";

/// WHAT THIS NODE SAYS OF ITS AGENTS' ENVELOPES, for the roster on the
/// owner's other nodes: for each Claude Code agent configured here, its
/// network, whether one is set, whether this machine holds it, and when
/// that was read — never its hosts, paths or secrets. Read here (a folder's
/// settings are read in a child process, so call it OFF the runtime — the
/// runner starts it in the background at start and every heartbeat, and
/// never waits on it: `refresh_envelopes_soon`), kept node-local, and
/// published in this node's entry of the synced node list
/// (`roles.agent_envelopes`, `published_envelopes`).
pub fn refresh_envelopes(state: &AppState) {
    #[cfg(test)]
    hold_refresh_for_test(state);
    let at = stamp(Utc::now());
    let said: serde_json::Map<String, Value> = state
        .store
        .agents()
        .unwrap_or_default()
        .iter()
        .filter(|a| super::has_envelope(a))
        .map(|agent| {
            let s = envelope_summary(state, agent);
            (
                agent.id.clone(),
                json!({"network": s["network"], "set": s["set"], "enforced": s["enforced"],
                       "at": at}),
            )
        })
        .collect();
    let _ = state
        .store
        .set_consolidation_state(ENVELOPES_KEY, &Value::Object(said).to_string());
}

/// Tests: the data homes whose envelope refresh is held, as a slow folder
/// read would hold it (released by taking the home off, or after ten
/// seconds).
#[cfg(test)]
pub(crate) static HOLD_REFRESH: std::sync::Mutex<Vec<std::path::PathBuf>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn hold_refresh_for_test(state: &AppState) {
    let home = state.home.root().to_path_buf();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until
        && HOLD_REFRESH
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&home)
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// What `refresh_envelopes` last read, for `publish_self` (cheap: one row).
pub fn published_envelopes(state: &AppState) -> Value {
    state
        .store
        .consolidation_state(ENVELOPES_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// An agent hosted on another node: its envelope as that node last said
/// (`refresh_envelopes`, published in the node list), with when, and
/// whether its host is live now — or that its host hasn't said (an older
/// build, or it hasn't published since the agent was set up there).
fn envelope_from_host(said: Option<&Value>, host: &Host) -> Value {
    let (node, live) = match host {
        Host::Elsewhere { node, alive, .. } => (node.as_str(), *alive),
        _ => ("", false),
    };
    match said.filter(|s| s.is_object()) {
        Some(s) => json!({
            "network": s["network"], "set": s["set"], "enforced": s["enforced"] == json!(true),
            "from_host": node, "as_of": s["at"], "host_live": live,
        }),
        None => json!({
            "unknown": true, "from_host": node, "host_live": live,
            "why": format!("{} hasn't said how it holds this agent — it runs an older \
                            Hearthloom, or hasn't published since the agent was set up there",
                           if node.is_empty() { "its host" } else { node }),
        }),
    }
}

/// AN AGENT'S MONTH, as its roster card shows it (with the viewer's vault
/// open, beside its charter and spend): its runs that ended this month (UTC)
/// — how many, how each ended (ok, failed, cancelled — its stop's among
/// them — refused), and the share the owner was asked about (its start or an
/// action; core `agent_month_runs`, one seek on the agent's index) — and
/// what it spent: priced runs at their price, subscription runs at what the
/// same tokens would cost through the API, labelled an estimate. The spend
/// is `budget::agent_spend` — THE ONE FUNCTION its budget's 80%/100% alert
/// counts by, so the card and the alert never disagree — read by the caller
/// (`spend`): the roster reads it ONCE per card, for the charter's budget
/// line and this, so the two never count different months (a roster built
/// across midnight on the 1st).
fn month_from(
    state: &AppState,
    agent_id: &str,
    today: chrono::NaiveDate,
    spend: Result<crate::budget::AgentSpend>,
) -> Result<Value> {
    let (from, to) = crate::budget::month_bounds(today);
    let runs = state.store.agent_month_runs(agent_id, &from, &to, true)?;
    let spend = spend?;
    let cents = |usd: f64| (usd * 100.0).round() / 100.0;
    let share = (runs.runs > 0)
        .then(|| (runs.needed_approval as f64 / runs.runs as f64 * 100.0).round() / 100.0);
    Ok(json!({
        "month": today.format("%Y-%m").to_string(),
        "runs": runs.runs,
        "ok": runs.ok,
        "failed": runs.failed,
        "cancelled": runs.cancelled,
        "stopped": runs.stopped,
        "refused": runs.refused,
        "needed_approval": runs.needed_approval,
        "approval_share": share,
        "spend": {
            "total_usd": cents(spend.total),
            "priced_usd": cents(spend.total - spend.subscription),
            "subscription_estimate_usd": cents(spend.subscription),
        },
    }))
}

/// `month_from`, reading the spend itself.
#[cfg(test)]
pub(crate) fn month(state: &AppState, agent_id: &str, today: chrono::NaiveDate) -> Result<Value> {
    month_from(
        state,
        agent_id,
        today,
        crate::budget::agent_spend(state, agent_id, today),
    )
}

/// What a card's month says when it can't be read.
pub const MONTH_UNAVAILABLE: &str = "this month's numbers couldn't be read";

/// AN AGENT'S MONTH ON ITS CARD: `month_from`, or — when its runs or its
/// spend can't be read (a busy database, a row that doesn't read) — the month
/// marked `unavailable` and nothing else, NEVER numbers: a zero would say it
/// ran and spent nothing. One agent's month that can't be read never fails
/// the roster, whose every card carries the Stop button.
fn month_on_card(
    state: &AppState,
    agent_id: &str,
    today: chrono::NaiveDate,
    spend: Result<crate::budget::AgentSpend>,
) -> Value {
    month_from(state, agent_id, today, spend).unwrap_or_else(|e| {
        tracing::warn!("roster: the month of agent {agent_id} couldn't be read: {e:#}");
        json!({"month": today.format("%Y-%m").to_string(), "unavailable": MONTH_UNAVAILABLE})
    })
}

/// How many waiting tasks a roster card lists (all are counted).
const CARD_WAITING: usize = 20;

/// How many approvals waiting for the owner a roster card lists, newest
/// first (all are counted, `approvals_total`).
const CARD_APPROVALS: usize = 20;

/// THE ROSTER: one card per agent the owner has, wherever it lives. Call
/// off the runtime (it reads the store, and a Claude Code agent's envelope
/// reads its folder's settings in a child process).
pub fn roster(state: &AppState) -> Result<Value> {
    roster_on(state, Utc::now().date_naive())
}

/// `roster`, its month the one `today` falls in (UTC).
pub(crate) fn roster_on(state: &AppState, today: chrono::NaiveDate) -> Result<Value> {
    let open = !state.store.vault_status().0;
    let hosts = Hosts::default();
    // one look at the node list for every card: the nodes that keep the
    // stop, and what each says of the envelopes of the agents it hosts
    let nodes = state.store.nodes().unwrap_or_default();
    let knowing: std::collections::HashSet<String> = nodes
        .iter()
        .filter(|n| n["roles"][STOP_ROLE] == json!(true))
        .filter_map(|n| n["node_id"].as_str().map(String::from))
        .collect();
    let envelopes_said: std::collections::HashMap<String, Value> = nodes
        .iter()
        .filter_map(|n| {
            Some((
                n["node_id"].as_str()?.to_string(),
                n["roles"]["agent_envelopes"].clone(),
            ))
        })
        .collect();
    let orders = super::orders::list_view(state)?;
    let orders = orders["orders"].as_array().cloned().unwrap_or_default();
    // the boards the viewer may see (a vaulted one only with its vault
    // open) — named by an agent's clearance, shown with the vault open
    let boards = if open {
        state.store.boards()?
    } else {
        Vec::new()
    };
    // what waits for the owner's OK, agent by agent — the viewer's, a page
    // each and every one counted — by one read for every card (a read per
    // card walked the whole backlog again for each agent)
    let mut approvals = state
        .store
        .pending_approvals_by_agent(open, CARD_APPROVALS)?;
    let mut cards = Vec::new();
    for (agent, _) in super::all_agents(state) {
        let host = hosts.of(state, &agent.id);
        let local = matches!(host, Host::Here(_) | Host::Disabled(_) | Host::Leaving(_));
        // every running task, however many wait behind it, and a page of
        // the waiting ones with their full count
        let open_tasks = state
            .store
            .agent_open_tasks(&agent.id, open, CARD_WAITING)?;
        let running: Vec<Value> = open_tasks.running.iter().map(task_line).collect();
        let queued: Vec<Value> = open_tasks.waiting.iter().map(task_line).collect();
        let its_orders: Vec<Value> = orders
            .iter()
            .filter(|o| o["order"]["agent_id"].as_str() == Some(agent.id.as_str()))
            .map(|o| {
                json!({
                    "id": o["order"]["id"], "name": o["order"]["name"],
                    "enabled": o["order"]["enabled"], "state": o["state"], "why": o["why"],
                    "next_run": o["next_run"], "last_run": o["last_run"],
                })
            })
            .collect();
        let (its_approvals, approvals_total) = approvals.remove(&agent.id).unwrap_or_default();
        let last_report = state.store.agent_last_report(&agent.id, open)?.map(|r| {
            json!({"episode_id": r.episode_id, "title": r.title, "at": r.at, "status": r.status,
                   "task": r.task, "line": super::work::asked_line(&r.asked),
                   "link": task_link(Some(&agent.id), &r.task)})
        });
        let harness = super::harness(&agent.harness);
        let mut card = json!({
            "id": agent.id,
            "name": agent.name,
            "harness": agent.harness,
            "harness_label": harness.map_or(agent.harness.as_str(), |h| h.label),
            "depth": harness.map(|h| h.depth),
            // a connected app calls in with its own key; nothing runs it
            "connected_app": harness.is_some_and(|h| h.connected_app),
            "enabled": agent.enabled,
            "host": host_json(state, &host, &knowing),
            "stopped": stop_json(state, &agent),
            "orders": its_orders,
            "last_report": last_report,
            "running": running,
            "queued": queued,
            "queued_total": open_tasks.waiting_total,
            "approvals": its_approvals,
            "approvals_total": approvals_total,
            "unread": state.store.agent_unread_count(&agent.id)?,
            "newest_message": super::agent_log::newest(state, &agent.id)?,
        });
        if open {
            let clearance = crate::http::clearance_json(state, &agent.id);
            let named: Vec<&str> = clearance["boards"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b.as_str())
                .collect();
            // this month's spend, read ONCE for the charter's budget line and
            // the month's: the two can never count different months
            let spend = crate::budget::agent_spend(state, &agent.id, today);
            card["charter"] =
                crate::http::charter_json_with(state, &agent.id, spend.as_ref().ok().copied());
            // this month's runs and spend — the ledger and how its runs went
            // are how it is set up to cost: only with the vault open; one
            // that can't be read says so on its card alone
            card["month"] = month_on_card(state, &agent.id, today, spend);
            card["boards"] = json!(boards
                .iter()
                .filter(|b| named.contains(&b.name.as_str()))
                .map(|b| json!({"name": b.name, "title": b.title, "compartment": b.compartment}))
                .collect::<Vec<_>>());
            card["clearance"] = clearance;
            // where it lives, read here; elsewhere, as its host last said
            card["envelope"] = match (super::has_envelope(&agent), local, &host) {
                (true, true, _) => envelope_summary(state, &agent),
                (true, false, Host::Elsewhere { node_id, .. }) => envelope_from_host(
                    envelopes_said.get(node_id).and_then(|e| e.get(&agent.id)),
                    &host,
                ),
                _ => Value::Null,
            };
        }
        cards.push(card);
    }
    Ok(json!({
        "locked": !open,
        "node": {"id": super::node_id(state), "name": super::node_name(state)},
        "agents": cards,
    }))
}

/* ————— the supervisor digest ————— */

/// The node-local key of a viewer's "last looked" mark. The viewer is the
/// per-viewer vault's name for it — never a secret (a session is named by
/// a digest of its cookie).
fn seen_key(viewer: &str) -> String {
    format!("supervision.seen.{viewer}")
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// WHERE "I'VE LOOKED" STANDS: everything that moved up to the second
/// `at` — or, with `within`, everything before that second and the part of
/// it a page showed: a second holding more than a page comes a page at a
/// time (`second_page`), its runs in this node's row order, then its
/// threads by name, so the mark says how far into it the viewer has seen —
/// its runs up to row `.0`, its threads up to `.1` ("" none). Written
/// `<at>` or `<at>#<row>#<thread>`; the row is this node's, as the mark is.
#[derive(Debug, Clone, PartialEq)]
struct Mark {
    at: String,
    within: Option<(i64, String)>,
}

impl Mark {
    fn whole(at: impl Into<String>) -> Self {
        Mark {
            at: at.into(),
            within: None,
        }
    }

    /// A mark as written, its stamp put in the one form stamps are stored
    /// in. None when it doesn't read as one.
    fn parse(raw: &str) -> Option<Mark> {
        let mut parts = raw.splitn(3, '#');
        let at = DateTime::parse_from_rfc3339(parts.next()?).ok()?;
        let at = stamp(at.with_timezone(&Utc));
        let within = match (parts.next(), parts.next()) {
            (None, _) => None,
            (Some(row), Some(thread)) => {
                Some((row.parse::<i64>().ok()?.max(0), thread.to_string()))
            }
            (Some(_), None) => return None,
        };
        Some(Mark { at, within })
    }

    fn text(&self) -> String {
        match &self.within {
            None => self.at.clone(),
            Some((row, thread)) => format!("{}#{row}#{thread}", self.at),
        }
    }

    /// What both marks say was seen: the later second, or within one second
    /// the longer stretch of its runs and of its threads (each is a stretch
    /// from the first, so the longer holds the shorter) — the whole second
    /// over any part of it.
    fn max(self, other: Mark) -> Mark {
        if self.at != other.at {
            return if self.at > other.at { self } else { other };
        }
        match (self.within, other.within) {
            (Some((r1, t1)), Some((r2, t2))) => Mark {
                at: self.at,
                within: Some((r1.max(r2), t1.max(t2))),
            },
            _ => Mark::whole(self.at),
        }
    }
}

/// Since when the digest counts for the current viewer.
fn last_looked(state: &AppState) -> Mark {
    let viewer = hearthloom_core::store::viewer_name();
    state
        .store
        .consolidation_state(&seen_key(&viewer))
        .ok()
        .flatten()
        .and_then(|t| Mark::parse(&t))
        .unwrap_or_else(|| Mark::whole(stamp(Utc::now() - Duration::hours(FIRST_LOOK_HOURS))))
}

/// When the current viewer last looked.
pub(super) fn last_looked_at(state: &AppState) -> String {
    last_looked(state).at
}

/// The current viewer has looked, up to `as_of` — the digest's own mark
/// (the end of the page it showed, so what it left for the next page, or
/// what arrived while it was read, is still news next time); with none
/// given, the mark of the page a digest would show now. Never into the
/// second `now` is in (what moves in it later must still be news), never
/// earlier than the mark it replaces. Call off the runtime.
pub fn mark_seen(state: &AppState, as_of: Option<&str>) -> Result<String> {
    let now = stamp(Utc::now());
    let held = last_looked(state);
    let mark = match as_of.and_then(Mark::parse) {
        Some(mark) => mark,
        None => {
            let open = !state.store.vault_status().0;
            moved_page(state, open, &held, &now, &|_| String::new())?.1
        }
    };
    let mark = if mark.at >= now {
        Mark::whole(second_before(&now))
    } else {
        mark
    };
    let viewer = hearthloom_core::store::viewer_name();
    let mark = mark.max(held).text();
    state
        .store
        .set_consolidation_state(&seen_key(&viewer), &mark)?;
    Ok(mark)
}

/// How many things that moved one look of the digest shows — a page, the
/// oldest first. "I've looked" acknowledges that page; the next look shows
/// the next one. Every one is counted.
const MOVED_PAGE: usize = 12;

/// The most stuck queued tasks, waiting board entries and held messages one
/// look lists (every one is counted).
const LISTED: usize = 50;

/// How many waiting board entries one read takes to be checked against the
/// vault (the digest reads on, a page at a time, until every one is read).
const ENTRIES_READ: usize = 1000;

/// How often one look steps on to the next stretch of what moved before it
/// shows an empty page (each read keeps only what is in this viewer's
/// sight, so a step finds something or reaches the end — rarely more than
/// two).
const MOVED_STEPS: usize = 8;

/// One thing that moved, and when it moved HERE (`moved_at`: a run seen to
/// finish, a thread seen to settle — written here or arriving by sync): what
/// the pages and marks go by, never the event time its node stamped, which
/// the item shows.
struct Moved {
    at: String,
    item: Value,
}

/// One second before a stamp (stamps have whole seconds); the stamp itself
/// if it can't be read.
fn second_before(t: &str) -> String {
    DateTime::parse_from_rfc3339(t)
        .map(|d| stamp(d.with_timezone(&Utc) - Duration::seconds(1)))
        .unwrap_or_else(|_| t.to_string())
}

/// One task's own page.
fn task_link(agent: Option<&str>, task: &str) -> String {
    agent.map_or("#/agents".into(), |a| format!("#/agents/{a}/tasks/{task}"))
}

/// A finished run as the digest lists it (when it finished, as its node
/// stamped it).
fn run_moved(
    run: hearthloom_core::store::FinishedRun,
    name_of: &dyn Fn(Option<&str>) -> String,
) -> Moved {
    let (task, report) = (run.task, run.report);
    Moved {
        item: json!({
            "kind": "run",
            "task": task.id,
            "agent": name_of(task.agent_id.as_deref()),
            "agent_id": task.agent_id,
            "status": task.status,
            "at": run.finished_at.as_deref().unwrap_or(&run.moved_at),
            "request": task.request.chars().take(120).collect::<String>(),
            "report": report.as_ref().map(|r| json!({"episode_id": r.episode_id, "title": r.title})),
            "link": task_link(task.agent_id.as_deref(), &task.id),
        }),
        at: run.moved_at,
    }
}

/// A settled thread as the digest lists it (when its latest settling
/// message was sent).
fn thread_moved(thread: hearthloom_core::store::SettledThread) -> Moved {
    Moved {
        item: json!({
            "kind": "thread",
            "between": thread.between,
            "at": thread.sent_at,
            "summary": thread.summary.as_ref().map(|r| json!({"episode_id": r.episode_id, "title": r.title})),
            "link": thread.summary.as_ref().map_or("#/agents".to_string(), |r| format!("#/episode/{}", r.episode_id)),
        }),
        at: thread.at,
    }
}

/// What moved after `after`, oldest first: runs that finished (each with
/// its report as the viewer may see it) and threads settled (one whose
/// summary isn't in view left out by the read itself) — at most `limit` of
/// each read, every one in this viewer's sight — and, when a kind had more
/// than that, the earliest time a kind's reading stopped at: from that
/// second on, not everything was read.
fn moved_between(
    state: &AppState,
    open: bool,
    after: &str,
    limit: usize,
    name_of: &dyn Fn(Option<&str>) -> String,
) -> Result<(Vec<Moved>, Option<String>)> {
    let mut items = Vec::new();
    let runs = state.store.agent_runs_finished(after, open, limit)?;
    let mut horizon = (runs.len() >= limit)
        .then(|| runs.last().map(|run| run.moved_at.clone()))
        .flatten();
    for run in runs {
        items.push(run_moved(run, name_of));
    }
    let (threads, read_to) = state.store.threads_settled(after, limit)?;
    if let Some(t) = read_to {
        horizon = Some(match horizon {
            Some(h) if h < t => h,
            _ => t,
        });
    }
    items.extend(threads.into_iter().map(thread_moved));
    items.sort_by(|a, b| a.at.cmp(&b.at));
    Ok((items, horizon))
}

/// A PAGE OF ONE CROWDED SECOND `at`, past what `within` says was shown of
/// it: its runs in this node's row order, then its threads by name, at
/// most `MOVED_PAGE` in all, every read bounded — never the whole second,
/// however much it holds. The mark: within the second, where the page
/// stopped; the second whole once nothing of it is left.
fn second_page(
    state: &AppState,
    open: bool,
    at: &str,
    within: &(i64, String),
    name_of: &dyn Fn(Option<&str>) -> String,
) -> Result<(Vec<Moved>, Mark)> {
    let mut next = within.clone();
    let mut items = Vec::new();
    let runs = state
        .store
        .agent_runs_finished_in_second(at, within.0, open, MOVED_PAGE + 1)?;
    let mut more = runs.len() > MOVED_PAGE;
    for (row, run) in runs.into_iter().take(MOVED_PAGE) {
        next.0 = row;
        items.push(run_moved(run, name_of));
    }
    if !more {
        // every run of it is shown: its threads fill the rest of the page
        let room = MOVED_PAGE - items.len();
        let threads = state
            .store
            .threads_settled_in_second(at, &within.1, room + 1)?;
        more = threads.len() > room;
        for thread in threads.into_iter().take(room) {
            next.1 = thread.thread.clone();
            items.push(thread_moved(thread));
        }
    }
    Ok((
        items,
        Mark {
            at: at.to_string(),
            within: more.then_some(next),
        },
    ))
}

/// THE PAGE OF WHAT MOVED one look shows after `since`, and the mark "I've
/// looked" may set: everything after `since` up to the mark is on the page
/// (or out of this viewer's sight), so acknowledging never passes what
/// wasn't shown. Oldest first, at most `MOVED_PAGE`; a page doesn't split a
/// second (stamps have whole seconds) — what shares the second of the first
/// thing left out comes on the next page — unless more than a page shares
/// that second: then it comes a page at a time (`second_page`), and the
/// mark says how far into it — once that second has ended: a page of the
/// second `now` is in leaves the mark before it, since what moves in it
/// later can sort before where the page stops. Only what is in this
/// viewer's sight is read, so hidden things never fill a page in place of
/// those after them. With
/// nothing left out, the mark is `now` less a second, so what lands in the
/// second the digest was read is still news next time.
fn moved_page(
    state: &AppState,
    open: bool,
    since: &Mark,
    now: &str,
    name_of: &dyn Fn(Option<&str>) -> String,
) -> Result<(Vec<Moved>, Mark)> {
    if let Some(within) = &since.within {
        // the rest of a second a page left part of
        let (items, mark) = second_page(state, open, &since.at, within, name_of)?;
        if !items.is_empty() {
            return Ok((items, mark));
        }
        // nothing of it left in sight: look on past it
    }
    let mut from = since.at.clone();
    for _ in 0..MOVED_STEPS {
        let (mut items, horizon) = moved_between(state, open, &from, MOVED_PAGE + 1, name_of)?;
        // the first second not shown whole: where a kind's reading stopped,
        // or where the page is full
        let mut left_at = horizon;
        if let Some(h) = &left_at {
            items.retain(|m| m.at < *h);
        }
        if items.len() > MOVED_PAGE {
            let first_left = items[MOVED_PAGE].at.clone();
            items.retain(|m| m.at < first_left);
            left_at = Some(first_left);
        }
        let Some(left_at) = left_at else {
            // everything after `since` was read, and is on this page
            return Ok((items, Mark::whole(second_before(now).max(from))));
        };
        let mark = second_before(&left_at);
        if mark <= from {
            // more than a page within the second right after `from`: a
            // page of it, and a mark that says how far into it
            let (items, mark) = second_page(state, open, &left_at, &(0, String::new()), name_of)?;
            if left_at.as_str() >= now {
                // that second isn't over: what moves in it from now on can
                // sort before where the page stops (a run that finishes
                // keeps its older row; a thread's name is any), so no part
                // of it is acknowledged — the page shows, and the mark stays
                // before it until the second has ended
                return Ok((items, Mark::whole(from)));
            }
            if !items.is_empty() {
                return Ok((items, mark));
            }
            // nothing of it is in sight now (it left the viewer's sight
            // between the reads): look on past it
            from = left_at;
            continue;
        }
        if !items.is_empty() {
            return Ok((items, Mark::whole(mark)));
        }
        // nothing before that second: look on from there
        from = mark;
    }
    Ok((Vec::new(), Mark::whole(from)))
}

/// May a viewer whose vault is locked see a line about what an agent wrote
/// on a board (a proposal's target, that an entry waits)? For each entry,
/// what it carries (`labels`, one list per entry), read again now: nothing
/// in the vault — a memory or note it carries may have moved there since it
/// was written — and nothing read with a vault open that can't be told
/// apart from it (`flow_check`'s rule for `all`). Read again for all of
/// them at once (`labels_read_again` keeps each label's place), never a
/// read per entry. Labels that can't be read keep every line out.
pub(crate) fn shown_while_locked(
    state: &AppState,
    labels: &[Vec<hearthloom_core::store::ContentLabel>],
) -> Vec<bool> {
    #[cfg(test)]
    super::work_for_test("labels read again");
    let all: Vec<hearthloom_core::store::ContentLabel> = labels.iter().flatten().cloned().collect();
    let Ok(fresh) = state.store.labels_read_again(&all) else {
        return vec![false; labels.len()];
    };
    if fresh.len() != all.len() {
        return vec![false; labels.len()];
    }
    // each entry is judged by its own labels, all of them passed over even
    // when the first already hides it
    let mut rest = fresh.as_slice();
    labels
        .iter()
        .map(|carried| {
            let (own, after) = rest.split_at(carried.len());
            rest = after;
            own.iter().all(|l| l.open_while_locked())
        })
        .collect()
}

/// One entry's answer (`shown_while_locked` for a single entry), for Ask's
/// read of one entry — a page of them reads all its entries' labels at
/// once.
pub(crate) fn shown_while_locked_one(
    state: &AppState,
    labels: &[hearthloom_core::store::ContentLabel],
) -> bool {
    shown_while_locked(state, &[labels.to_vec()])
        .into_iter()
        .next()
        .unwrap_or(false)
}

/// THE SUPERVISOR DIGEST: counts first — every item, not only those listed
/// — then the items, each linking to its place. What moved comes a page at
/// a time, oldest first: `as_of` is the page's mark, which "I've looked"
/// sets (`mark_seen`), so nothing left for the next page is passed. Every
/// line through the vault rules (see the module comment). Call off the
/// runtime.
pub fn digest(state: &AppState) -> Result<Value> {
    let open = !state.store.vault_status().0;
    let since = last_looked(state);
    let now = Utc::now();
    let names: std::collections::HashMap<String, String> = super::all_agents(state)
        .into_iter()
        .map(|(a, _)| (a.id, a.name))
        .collect();
    let name_of = |id: Option<&str>| -> String {
        id.and_then(|id| names.get(id).cloned())
            .unwrap_or_else(|| "an agent".into())
    };

    // WHAT MOVED: runs that finished (each with its report, as the viewer
    // may see it), and threads settled — a page, and how many in all (past
    // the mark: with a second partly seen, the rest of that second too)
    let (page, as_of) = moved_page(state, open, &since, &stamp(now), &name_of)?;
    let moved: Vec<Value> = page.into_iter().map(|m| m.item).collect();
    let mut moved_total = state.store.agent_runs_finished_count(&since.at, open)?
        + state.store.threads_settled_count(&since.at)?;
    if let Some((row, thread)) = &since.within {
        moved_total += state
            .store
            .agent_runs_finished_in_second_count(&since.at, *row, open)?
            + state
                .store
                .threads_settled_in_second_count(&since.at, thread)?;
    }

    // WHAT'S STUCK: failing and waiting orders, runs waiting on a node or a
    // reason, tasks past their time, budgets near their limit
    let mut stuck = Vec::new();
    let orders = super::orders::list_view(state)?;
    for o in orders["orders"].as_array().into_iter().flatten() {
        if matches!(o["state"].as_str(), Some("failing" | "waiting")) {
            stuck.push(json!({
                "kind": "order",
                "state": o["state"],
                "agent": o["agent"]["name"].as_str().map(String::from)
                    .unwrap_or_else(|| name_of(o["order"]["agent_id"].as_str())),
                "order": o["order"]["name"],
                "why": o["why"],
                "link": "#/agents",
            }));
        }
    }
    // each agent's time limit as the node that hosts it holds it: read here
    // for an agent configured here, as its host said in the node list
    // (`roles.agent_limits`) for one hosted elsewhere
    let mut limits: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let said: std::collections::HashMap<String, Value> = state
        .store
        .nodes()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| {
            Some((
                n["node_id"].as_str()?.to_string(),
                n["roles"]["agent_limits"].clone(),
            ))
        })
        .collect();
    for (agent, node_id, _) in state.store.agent_directory().unwrap_or_default() {
        if let Some(secs) = said
            .get(&node_id)
            .and_then(|l| l[&agent.id].as_i64())
            .filter(|s| *s > 0)
        {
            limits.insert(agent.id, secs);
        }
    }
    for agent in state.store.agents().unwrap_or_default() {
        limits.insert(agent.id, super::agent_time_limit_secs(&agent.config));
    }
    // every running task (none is left out behind a backlog), and the
    // queued ones that look stuck — listed up to a page, every one counted
    let quiet_since = stamp(now - Duration::minutes(QUEUED_TOO_LONG_MINS));
    let (stuck_queued, stuck_queued_total) =
        state.store.stuck_queued_tasks(open, &quiet_since, LISTED)?;
    let stuck_unlisted = stuck_queued_total.saturating_sub(stuck_queued.len());
    let open_tasks = state
        .store
        .running_agent_tasks_all(open)?
        .into_iter()
        .chain(stuck_queued);
    for task in open_tasks {
        let agent = name_of(task.agent_id.as_deref());
        let waiting = task
            .error
            .as_deref()
            .filter(|e| e.starts_with("waiting"))
            .map(|e| e.trim_start_matches("waiting: ").to_string());
        let since_update = DateTime::parse_from_rfc3339(&task.updated_at)
            .map(|t| (now - t.with_timezone(&Utc)).num_minutes())
            .unwrap_or(0);
        // its limit as `expire_overdue` reads it: a procedure's own, else
        // its agent's — where that isn't known (its host hasn't said), the
        // longest any agent can have, so it is never called late too soon
        let limit = super::run_limit_secs(
            &task,
            task.agent_id
                .as_ref()
                .and_then(|id| limits.get(id))
                .copied(),
        );
        let limit_mins = limit.unwrap_or(super::LONGEST_AGENT_LIMIT_SECS) / 60;
        let line = match (task.status.as_str(), waiting) {
            ("queued", Some(why)) => Some(("waiting", why)),
            ("queued", None) => Some((
                "overdue",
                format!("queued for {since_update} minutes and not started — is its node on?"),
            )),
            ("running", _) if since_update > limit_mins => Some((
                "overdue",
                match limit {
                    Some(_) => format!(
                        "running for {since_update} minutes, past its {limit_mins}-minute limit"
                    ),
                    None => format!(
                        "running for {since_update} minutes, past the longest limit an agent \
                         can have ({limit_mins} minutes); its host hasn't said its own"
                    ),
                },
            )),
            _ => None,
        };
        if let Some((kind, why)) = line {
            stuck.push(json!({
                "kind": kind,
                "agent": agent,
                "agent_id": task.agent_id,
                "task": task.id,
                "request": task.request.chars().take(120).collect::<String>(),
                "why": why,
                "link": task_link(task.agent_id.as_deref(), &task.id),
            }));
        }
    }
    // spend is the ledger's, which the vault keeps: only with it open
    if open {
        let today = now.date_naive();
        for (agent, _) in super::all_agents(state) {
            let Some(budget) = state
                .store
                .agent_charter(&agent.id)
                .ok()
                .and_then(|c| c.budget_usd)
                .filter(|b| *b > 0.0)
            else {
                continue;
            };
            let Ok(spend) = crate::budget::agent_spend(state, &agent.id, today) else {
                continue;
            };
            if spend.total >= budget * 0.8 {
                stuck.push(json!({
                    "kind": "budget",
                    "agent": agent.name,
                    "level": if spend.total >= budget { 100 } else { 80 },
                    "spent_usd": (spend.total * 100.0).round() / 100.0,
                    "budget_usd": budget,
                    "link": "#/agents",
                }));
            }
        }
    }

    // WHAT NEEDS THE OWNER: approvals first, since a run waits on each, then
    // work suggested for an agent, proposed posts and held entries on boards,
    // held sends
    let mut needs = Vec::new();
    // the newest listed, every one the viewer may see counted
    let (approvals, approvals_total) = state.store.pending_approvals_page(open, LISTED)?;
    let approvals_unlisted = approvals_total.saturating_sub(approvals.len());
    for a in approvals {
        needs.push(json!({
            "kind": "approval",
            "id": a["id"],
            "agent": name_of(a["agent_id"].as_str()),
            "what": if a["kind"] == "dispatch" { "start a task" } else { "allow an action" },
            "summary": a["summary"],
            "link": "#/agents",
        }));
    }
    let mut jobs = super::suggested::waiting(state)?;
    let jobs_unlisted = jobs.len().saturating_sub(LISTED);
    jobs.truncate(LISTED);
    needs.append(&mut jobs);
    // an entry's target and its waiting are the agent's words, which can
    // carry a memory: for a locked viewer, only an entry whose labels, read
    // again now, hold nothing of the vault — the line left out, and not
    // counted, otherwise. With the vault open nothing is left out: the
    // first `LISTED` are listed and every one counted by one statement.
    // Locked, they are read a page at a time to the end, so entries left
    // out never stand in for those after them — each page's labels read
    // again at once — every one shown counted, the first `LISTED` listed
    let mut entries = Vec::new();
    let mut entries_shown = 0usize;
    if open {
        entries = state.store.board_entries_waiting(None, LISTED)?.entries;
        entries_shown = state.store.board_entries_waiting_count()?;
    } else {
        let mut cursor = None;
        loop {
            let page = state
                .store
                .board_entries_waiting(cursor.as_ref(), ENTRIES_READ)?;
            let carried: Vec<_> = page
                .entries
                .iter()
                .map(|(_, entry)| entry.carried_labels())
                .collect();
            let shown = shown_while_locked(state, &carried);
            for ((board, entry), shown) in page.entries.into_iter().zip(shown) {
                if shown {
                    entries_shown += 1;
                    if entries.len() < LISTED {
                        entries.push((board, entry));
                    }
                }
            }
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
    }
    let entries_unlisted = entries_shown.saturating_sub(entries.len());
    for (board, entry) in entries {
        needs.push(json!({
            "kind": if entry.status == "held" { "held_entry" } else { "proposal" },
            "board": board.name,
            "writer": entry.writer_name,
            "target": entry.target,
            "id": entry.id,
            "link": format!("#/notes/{}", board.id),
        }));
    }
    let held = state.store.messages_held(LISTED)?;
    let held_unlisted = state
        .store
        .messages_held_count()?
        .saturating_sub(held.len());
    for m in held {
        needs.push(json!({
            "kind": "held_send",
            "id": m.id,
            "from": m.sender_name,
            "to": m.recipient_name,
            "link": "#/agents",
        }));
    }
    let stopped: Vec<String> = state
        .store
        .agents_stopped()?
        .into_iter()
        .filter_map(|id| names.get(&id).cloned())
        .collect();
    Ok(json!({
        "since": since.at,
        // the mark of the page of what moved: "I've looked" sets it
        "as_of": as_of.text(),
        "locked": !open,
        // every item in each group, whether listed or not
        "counts": {
            "moved": moved_total.max(moved.len()),
            "stuck": stuck.len() + stuck_unlisted,
            "needs_you": needs.len()
                + jobs_unlisted
                + approvals_unlisted
                + entries_unlisted
                + held_unlisted,
        },
        "moved": moved,
        "stuck": stuck,
        "needs_you": needs,
        "stopped": stopped,
    }))
}
