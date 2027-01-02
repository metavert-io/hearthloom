//! Agents (v55; the design log 2026-10-17). Ask may now ACT: when the user
//! asks for something to be done, Ask proposes a task and hands it to an
//! agent harness (Claude Code, Hermes, OpenClaw — later an internal one).
//! Hearthloom is the memory and the conscience; the harness is the hands.
//!
//! This module holds the four pieces of state and the one pure rule:
//! - `agents` — configured bridges. Node-local: an address and a secret
//!   belong to one machine (the secret itself lives in .env.sealed; only
//!   its NAME is stored here).
//! - `governance` — the autonomy policy: row `global` plus one optional
//!   override row per agent. Per kind of action: auto / ask / never.
//!   Default: ask for everything (Jon, 2026-10-17: "default ask first").
//! - `agent_tasks` — what Ask handed off, and how it went.
//! - `agent_approvals` — every decision: the dispatch itself, and each
//!   tool call a harness routes back for permission.
//! - `decide` — THE RULE. Pure; everything that gates an action calls it.
//!
//! Visibility: configuration and the activity log are vault-gated in the
//! HTTP layer (the Agents page). A task born from a sensitive ask (vault
//! open) is `sensitive`: its details and approvals stay behind the vault.

use anyhow::{anyhow, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::clearance::ContentLabel;
use super::given_note::{close_brief, put_away_sql};
use super::{record_mutation, Actor, Store};
use crate::time::now_utc;
use crate::unseen;

/// The kinds of action a policy governs. `other` is anything a harness
/// asks about that maps to none of the rest — it is never auto unless the
/// user set it so.
pub const ACTION_CLASSES: &[&str] = &[
    "read",         // read the record, local files, web search
    "write_record", // add or change tasks / notes in Hearthloom
    "communicate",  // email, messages, posts — anything sent to a person
    "schedule",     // calendar events, invitations
    "spend",        // purchases, payments, transfers
    "files",        // write or delete files, run commands
    "web",          // fetch or browse pages, submit forms
    "friends",      // query or write to other people's Hearthlooms
    "other",
];

/// Kinds of action that can carry data OUT of the record or change
/// something — every class but `read`. A calendar invite reaches its
/// guests and a note can plant the next instruction, so `schedule` and
/// `write_record` belong here too. After a task has read content the user
/// didn't write, these are the path an injected instruction takes; the
/// taint rule in `decide` asks about them, and about reads as well.
pub const TAINT_SENSITIVE: &[&str] = &[
    "communicate",
    "spend",
    "files",
    "web",
    "friends",
    "schedule",
    "write_record",
    "other",
];

pub const HARNESSES: &[&str] = &[
    "claude_code",
    "hermes",
    "openclaw",
    "antigravity",
    "codex",
    "internal",
    // a connected app (ChatGPT, Claude, another MCP client): an agent
    // Hearthloom never runs — it comes in by its own key (daemon
    // `agents/connections.rs`)
    "connection",
];

pub const MODES: &[&str] = &["auto", "ask", "never"];

/// The most of a task's brief a task keeps, in characters (made, or given
/// a new one): room for the task and its note (`agents/given_note.rs`, which
/// refuses one that is longer). A brief built to carry fenced text (the daemon's
/// `chain::chained_brief`) fits itself within it, so its closing tag is
/// never the part cut off.
pub const TASK_BRIEF_CHARS: usize = 16_000;

/// The note a chained task carries while one pass hands its fetch on
/// (`Store::claim_chained_task`).
pub const CHAIN_CLAIMED: &str = "waiting: handing on what its fetch task brought back";

/// How long a chained task's claim holds: far longer than handing a fetch
/// on takes. One older is the claim of a pass that stopped part way.
const CHAIN_CLAIM_SECS: i64 = 300;

/// Named starting points for the policy matrix.
pub const PRESETS: &[(&str, &[(&str, &str)])] = &[
    ("cautious", &[]),
    (
        "assistant",
        &[("read", "auto"), ("web", "auto"), ("write_record", "auto")],
    ),
    (
        "delegate",
        &[
            ("read", "auto"),
            ("web", "auto"),
            ("write_record", "auto"),
            ("communicate", "auto"),
            ("schedule", "auto"),
            ("friends", "auto"),
        ],
    ),
];

/// A resolved policy: one mode per class, plus the two rules on top.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Policy {
    pub modes: std::collections::BTreeMap<String, String>,
    /// The taint rule. Overridable (Jon, 2026-10-17, decision C) — the UI
    /// warns when it is off.
    pub taint_guard: bool,
    pub tasks_per_day: u32,
    pub actions_per_task: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            modes: ACTION_CLASSES
                .iter()
                .map(|c| (c.to_string(), "ask".to_string()))
                .collect(),
            taint_guard: true,
            tasks_per_day: 25,
            actions_per_task: 60,
        }
    }
}

impl Policy {
    pub fn mode(&self, class: &str) -> &str {
        self.modes.get(class).map(String::as_str).unwrap_or("ask")
    }
    /// A preset applied over the all-ask default.
    pub fn preset(name: &str) -> Option<Policy> {
        let (_, entries) = PRESETS.iter().find(|(n, _)| *n == name)?;
        let mut policy = Policy::default();
        for (class, mode) in entries.iter() {
            policy.modes.insert(class.to_string(), mode.to_string());
        }
        Some(policy)
    }
}

/// What may happen with one action.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "decision", content = "reason", rename_all = "lowercase")]
pub enum Decision {
    Auto,
    Ask(String),
    Never(String),
}

/// THE RULE. `class` unknown → treated as `other`. Never wins; then the
/// taint rule: once a task has read content the user didn't write, EVERY
/// action needs a human, whatever its class, mode or preset. The classes
/// are the model's own claim about the task, and a read can fetch the
/// next instruction or carry what it found into the step after it. Only
/// the owner's own switch (`taint_guard`, decision C) turns this off.
pub fn decide(policy: &Policy, class: &str, tainted: Option<&str>) -> Decision {
    let class = if ACTION_CLASSES.contains(&class) {
        class
    } else {
        "other"
    };
    let mode = policy.mode(class);
    if mode == "never" {
        return Decision::Never(format!(
            "your agent settings don't allow \"{class}\" actions"
        ));
    }
    if let Some(why) = tainted.filter(|_| policy.taint_guard) {
        return Decision::Ask(if TAINT_SENSITIVE.contains(&class) {
            format!("this task read {why}, so \"{class}\" actions need your OK even where they're set to automatic")
        } else {
            format!("this task read {why}, so even \"{class}\" actions need your OK: what it reads next could carry those instructions further")
        });
    }
    match mode {
        "auto" => Decision::Auto,
        _ => Decision::Ask(format!("\"{class}\" actions are set to ask first")),
    }
}

/// The strictest decision across several classes (a task needing three
/// kinds of action needs approval if any one does). A task that names no
/// class is `other` — never automatic for want of a claim.
pub fn decide_all(policy: &Policy, classes: &[String], tainted: Option<&str>) -> Decision {
    if classes.is_empty() {
        return decide(policy, "other", tainted);
    }
    let mut out = Decision::Auto;
    for class in classes {
        match decide(policy, class, tainted) {
            Decision::Never(r) => return Decision::Never(r),
            Decision::Ask(r) if out == Decision::Auto => out = Decision::Ask(r),
            _ => {}
        }
    }
    out
}

/// Parse a stored or submitted policy. Unknown classes and modes are
/// dropped; missing classes are `ask`; limits are clamped. `overrides`
/// = an agent's row, which only carries the classes it changes.
fn parse_policy(raw: &Value, base: &Policy, overrides_only: bool) -> Policy {
    let mut policy = base.clone();
    if let Some(modes) = raw.get("modes").and_then(|m| m.as_object()) {
        for (class, mode) in modes {
            if ACTION_CLASSES.contains(&class.as_str()) {
                if let Some(mode) = mode.as_str().filter(|m| MODES.contains(m)) {
                    policy.modes.insert(class.clone(), mode.to_string());
                }
            }
        }
    }
    if !overrides_only || raw.get("taint_guard").is_some() {
        if let Some(guard) = raw.get("taint_guard").and_then(|g| g.as_bool()) {
            policy.taint_guard = guard;
        }
    }
    if let Some(n) = raw.get("tasks_per_day").and_then(|n| n.as_u64()) {
        policy.tasks_per_day = n.clamp(1, 1000) as u32;
    }
    if let Some(n) = raw.get("actions_per_task").and_then(|n| n.as_u64()) {
        policy.actions_per_task = n.clamp(1, 10_000) as u32;
    }
    policy
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub harness: String,
    pub config: Value,
    pub secret_name: Option<String>,
    pub key_id: Option<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AgentIn {
    pub name: String,
    pub harness: String,
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// A job to be made: whose it is, what was asked for, what it is told, and
/// what is behind both.
#[derive(Debug, Clone, Default)]
pub struct NewAgentTask<'a> {
    pub ask_id: Option<&'a str>,
    pub agent_id: Option<&'a str>,
    pub request: &'a str,
    pub brief: &'a str,
    pub classes: &'a [String],
    pub tainted: Option<&'a str>,
    pub sensitive: bool,
    /// Of the outside text that tainted it.
    pub taint_labels: &'a [ContentLabel],
    /// Why its brief was cut back, if it was.
    pub brief_limited: Option<&'a str>,
    /// Of what the brief carries.
    pub brief_labels: &'a [ContentLabel],
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTaskRow {
    pub id: String,
    pub ask_id: Option<String>,
    pub agent_id: Option<String>,
    pub request: String,
    pub brief: String,
    pub classes: Vec<String>,
    pub tainted: Option<String>,
    pub sensitive: bool,
    pub status: String,
    pub result: Option<String>,
    pub error: Option<String>,
    pub node: Option<String>,
    pub actions: i64,
    pub created_at: String,
    pub updated_at: String,
    /// Everything outside the owner's own words the task read (v61):
    /// `[{what, tool, at}]`, oldest first. `tainted` keeps the first.
    #[serde(default)]
    pub inputs: Value,
    /// Everything it wrote: `[{kind, id, at}]` (a proposal, a note…).
    #[serde(default)]
    pub outputs: Value,
    /// The labels of the outside text that tainted it (v74, store
    /// `clearance.rs`) — where it came from, who wrote it — beside the
    /// reason string in `tainted`, so a later phase can tell trusted
    /// chains apart. Recording them changes no decision.
    #[serde(default)]
    pub taint_labels: Vec<ContentLabel>,
    /// Why the brief Ask wrote was cut back to the owner's own words (the
    /// flow check refused what it drew on, for this agent's clearance);
    /// None = sent as written.
    #[serde(default)]
    pub brief_limited: Option<String>,
    /// The labels of what the brief carries (v74): the owner's words, and
    /// Ask's text with everything it drew on, or the memories a cut-back
    /// brief names. The runner checks them again, read fresh, against the
    /// agent's clearance right before it hands the brief over (daemon
    /// `agents::clearance::brief_at_dispatch`). Empty = not recorded (an
    /// older node made the task): read as Ask's own text.
    #[serde(default)]
    pub brief_labels: Vec<ContentLabel>,
    /// The envelope it runs under (v75): None = its agent's own;
    /// `fetch` (`PRESET_FETCH`) = network as the agent's envelope says, no
    /// secrets, no record key, writes only in a scratch folder of its own.
    #[serde(default)]
    pub preset: Option<String>,
    /// The fetch task whose output this task takes as an input (v75): it
    /// waits until that one finishes, then its brief gets the output as
    /// quoted data — only if the flow check lets it through.
    #[serde(default)]
    pub chain_from: Option<String>,
    /// The labels of what this task brought back (v75): set when a fetch
    /// task finishes — its output is outside text, and it may echo
    /// whatever its brief carried.
    #[serde(default)]
    pub output_labels: Vec<ContentLabel>,
    /// The standing order this task is a run of (v78), if any.
    #[serde(default)]
    pub order_id: Option<String>,
    /// Which run of it: `<kind>@<RFC 3339 UTC>` (store `orders.rs`).
    #[serde(default)]
    pub order_slot: Option<String>,
    /// How much of what the owner told its agent stood in front of this run
    /// (v91, store `guidance.rs`): `{n, newest}`, and never the words. Null =
    /// nothing did.
    #[serde(default)]
    pub told: Value,
}

/// The fetch envelope: a task that brings outside text in, kept apart
/// from the task that acts on it.
pub const PRESET_FETCH: &str = "fetch";

/// THE BUNDLES OF AN AGENT THIS NODE HANDED OUT that may still land on the
/// other node: `consolidation_state` key prefix (+ the agent id), a JSON
/// list of move ids, `[]` when none is out. Node-local (the daemon's
/// `MovesOut`, written by `pack` before it marks the agent leaving), so
/// nothing a peer sends undoes it: while one is out, no task of the agent
/// starts here (`start_agent_task`).
pub const MOVES_OUT_KEY: &str = "agents.move.out.";

/// Task lifecycle. `proposed` waits for the user's go (ask-first);
/// `queued` is cleared to run and waits for the node that hosts its agent.
pub const TASK_STATUSES: &[&str] = &[
    "proposed",
    "queued",
    "running",
    "done",
    "failed",
    "cancelled",
    "refused",
];

/// The statuses a task ends in. None is ever left: not on this node
/// (`move_agent_task`), and not by a peer's copy (`agents_sync_apply`).
pub const TASK_ENDED: &[&str] = &["done", "failed", "cancelled", "refused"];

/// `TASK_ENDED` as an SQL list, `('done', …)`.
fn ended_sql() -> String {
    let quoted: Vec<String> = TASK_ENDED.iter().map(|s| format!("'{s}'")).collect();
    format!("({})", quoted.join(", "))
}

fn row_to_agent(row: &rusqlite::Row) -> rusqlite::Result<AgentRow> {
    Ok(AgentRow {
        id: row.get(0)?,
        name: row.get(1)?,
        harness: row.get(2)?,
        config: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_else(|_| json!({})),
        secret_name: row.get(4)?,
        key_id: row.get(5)?,
        enabled: row.get::<_, i64>(6)? != 0,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

const AGENT_COLS: &str =
    "id, name, harness, config, secret_name, key_id, enabled, created_at, updated_at";
pub(super) const TASK_COLS: &str =
    "id, ask_id, agent_id, request, brief, classes, tainted, sensitive, status,
     result, error, node, actions, created_at, updated_at, inputs, outputs, taint_labels,
     brief_limited, brief_labels, preset, chain_from, output_labels, order_id, order_slot, told";

pub(super) fn row_to_task(row: &rusqlite::Row) -> rusqlite::Result<AgentTaskRow> {
    Ok(AgentTaskRow {
        id: row.get(0)?,
        ask_id: row.get(1)?,
        agent_id: row.get(2)?,
        request: row.get(3)?,
        brief: row.get(4)?,
        classes: serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or_default(),
        tainted: row.get(6)?,
        sensitive: row.get::<_, i64>(7)? != 0,
        status: row.get(8)?,
        result: row.get(9)?,
        error: row.get(10)?,
        node: row.get(11)?,
        actions: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        inputs: serde_json::from_str(&row.get::<_, String>(15)?).unwrap_or_else(|_| json!([])),
        outputs: serde_json::from_str(&row.get::<_, String>(16)?).unwrap_or_else(|_| json!([])),
        taint_labels: serde_json::from_str(&row.get::<_, String>(17)?).unwrap_or_default(),
        brief_limited: row.get(18)?,
        // labels that can't be read let nothing through (fail closed)
        brief_labels: serde_json::from_str(&row.get::<_, String>(19)?).unwrap_or_else(|_| {
            vec![ContentLabel::unlabeled(
                "a brief whose labels couldn't be read",
                false,
            )]
        }),
        preset: row.get(20)?,
        chain_from: row.get(21)?,
        // labels that can't be read let nothing through (fail closed)
        output_labels: serde_json::from_str(&row.get::<_, String>(22)?).unwrap_or_else(|_| {
            vec![ContentLabel::unlabeled(
                "an output whose labels couldn't be read",
                false,
            )]
        }),
        order_id: row.get(23)?,
        order_slot: row.get(24)?,
        told: (row.get::<_, Option<String>>(25)?)
            .and_then(|told| serde_json::from_str(&told).ok())
            .unwrap_or_default(),
    })
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}

/// The agent that reads with a key — run for every request by a scoped
/// key that names no agent, so it searches `idx_agents_key_id` (v74).
const AGENT_HOLDING_KEY_SQL: &str = "SELECT id FROM agents WHERE key_id = ?1 LIMIT 1";

/// Config keys an agent may carry (non-secret). Anything else is dropped.
const CONFIG_KEYS: &[&str] = &[
    "url",
    "workdir",
    "model",
    "agent_id",
    "allowed_tools",
    "notes",
    "claude_path",
    "agy_path",
    // Antigravity (daemon agents/agy.rs): the vetted install
    "agy_dir",
    // Codex (daemon agents/codex.rs): Node, the vetted install, its home
    "node_path",
    "adapter_dir",
    "codex_home",
    // a connected app: which client it is, how it signs in (oauth | key)
    // and, for another client signing in with OAuth, its one return
    // address (daemon agents/connections.rs)
    "client",
    "sign_in",
    "redirect_uri",
    "timeout_secs",
    "areas",
];

fn clean_config(config: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(obj) = config.as_object() {
        for (k, v) in obj {
            if CONFIG_KEYS.contains(&k.as_str()) && (v.is_string() || v.is_array() || v.is_number())
            {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// The config key that holds a Claude Code agent's capability ENVELOPE
/// (v75; daemon `agents/envelope.rs`): node-local like the rest of the
/// config, written only through `set_agent_envelope` (checked by the
/// daemon first), kept by an ordinary save, carried when the agent moves.
pub const ENVELOPE_KEY: &str = "envelope";

/// The config key that holds what a Claude Code agent is GIVEN for its
/// runs (0.5.102; daemon `agents/tools.rs`): the tool servers it may use,
/// each with the tool list the owner saw when granting it, and the adopted
/// skills its runs get. Node-local like the envelope, written only through
/// `set_agent_bridge` (owner + vault), kept by an ordinary save, carried
/// when the agent moves.
pub const BRIDGE_KEY: &str = "bridge";

/// `clean` with the envelope and the bridge `from` held (objects), if any.
/// Program paths the dashboard's agent form never shows (set through the
/// API): a save that doesn't name one keeps the one held — a form save
/// would otherwise wipe it. Naming it (`""` to clear) changes it.
const KEPT_UNLESS_NAMED: &[&str] = &[
    "claude_path",
    "agy_path",
    "agy_dir",
    "node_path",
    "adapter_dir",
    "codex_home",
];

fn keep_unnamed(mut clean: Value, input: &Value, held: &Value) -> Value {
    if let Some(map) = clean.as_object_mut() {
        for key in KEPT_UNLESS_NAMED {
            if input.get(*key).is_none() {
                if let Some(v) = held.get(*key).filter(|v| v.is_string()) {
                    map.insert((*key).into(), v.clone());
                }
            }
        }
    }
    clean
}

fn with_envelope(mut clean: Value, from: &Value) -> Value {
    if let Some(map) = clean.as_object_mut() {
        for key in [ENVELOPE_KEY, BRIDGE_KEY] {
            if let Some(held) = from.get(key).filter(|e| e.is_object()) {
                map.insert(key.into(), held.clone());
            }
        }
    }
    clean
}

impl Store {
    /* ————— agents (node-local configuration) ————— */

    pub fn agents(&self) -> Result<Vec<AgentRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {AGENT_COLS} FROM agents ORDER BY created_at"
        ))?;
        let rows = stmt.query_map([], row_to_agent)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// The agent configured here that reads with this key (its `key_id`),
    /// if any — one lookup on `idx_agents_key_id`, for the request path
    /// (a key minted before keys named their agent).
    pub fn agent_holding_key(&self, key_id: &str) -> Result<Option<String>> {
        let conn = self.lock();
        conn.query_row(AGENT_HOLDING_KEY_SQL, [key_id], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    pub fn agent(&self, id: &str) -> Result<Option<AgentRow>> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {AGENT_COLS} FROM agents WHERE id = ?1"),
            [id],
            row_to_agent,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Create (id None) or update an agent's non-secret configuration.
    pub fn save_agent(&self, actor: &Actor, id: Option<&str>, input: &AgentIn) -> Result<AgentRow> {
        let name = input.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > 60 {
            return Err(anyhow!("an agent needs a name of up to 60 characters"));
        }
        if !HARNESSES.contains(&input.harness.as_str()) {
            return Err(anyhow!("harness must be one of {HARNESSES:?}"));
        }
        let now = now_utc();
        let id = match id {
            Some(id) => {
                // the envelope is set on its own (checked); a save keeps it
                let held = self
                    .agent(id)?
                    .map(|a| a.config)
                    .unwrap_or_else(|| json!({}));
                let config = with_envelope(
                    keep_unnamed(clean_config(&input.config), &input.config, &held),
                    &held,
                )
                .to_string();
                let conn = self.lock();
                let changed = conn.execute(
                    "UPDATE agents SET name = ?2, harness = ?3, config = ?4,
                         enabled = COALESCE(?5, enabled), updated_at = ?6 WHERE id = ?1",
                    rusqlite::params![
                        id,
                        name,
                        input.harness,
                        config,
                        input.enabled.map(i64::from),
                        now
                    ],
                )?;
                if changed == 0 {
                    return Err(anyhow!("no such agent"));
                }
                id.to_string()
            }
            None => {
                let id = new_id("ag");
                let config = clean_config(&input.config).to_string();
                let mut conn = self.lock();
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO agents (id, name, harness, config, enabled, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    rusqlite::params![id, name, input.harness, config, input.enabled.unwrap_or(true) as i64, now],
                )?;
                // a new agent starts with no memory of the record, stored
                // with it (v77), until the owner raises it
                super::clearance::start_with_no_memory(&tx, &id)?;
                tx.commit()?;
                super::journal_row(&conn, actor, "governance", "governance", &id, "update")?;
                id
            }
        };
        let conn = self.lock();
        super::journal_row(&conn, actor, "agent", "agents", &id, "update")?;
        record_mutation(
            &conn,
            actor,
            "agent_saved",
            &format!("agent_saved:{id}:{now}"),
            &json!({"id": id, "name": name, "harness": input.harness}),
        )?;
        drop(conn);
        self.agent(&id)?
            .ok_or_else(|| anyhow!("agent vanished after write"))
    }

    /// When a task's run started here (None: it never started).
    pub fn agent_task_started_at(&self, id: &str) -> Result<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT started_at FROM agent_tasks WHERE id = ?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Set (Some) or clear (None) what an agent's runs are given — tool
    /// servers and skills (`BRIDGE_KEY`); the daemon checks it first
    /// (`agents/tools.rs`); only the owner with the vault open reaches this.
    pub fn set_agent_bridge(
        &self,
        actor: &Actor,
        id: &str,
        bridge: Option<&Value>,
    ) -> Result<AgentRow> {
        self.set_agent_config_key(actor, id, BRIDGE_KEY, bridge, "agent_bridge_set")
    }

    /// Set (Some) or clear (None) an agent's capability envelope — the
    /// daemon checks it first (`agents/envelope.rs`); only the owner with
    /// the vault open reaches this. Journaled with the agent's row.
    pub fn set_agent_envelope(
        &self,
        actor: &Actor,
        id: &str,
        envelope: Option<&Value>,
    ) -> Result<AgentRow> {
        self.set_agent_config_key(actor, id, ENVELOPE_KEY, envelope, "agent_envelope_set")
    }

    fn set_agent_config_key(
        &self,
        actor: &Actor,
        id: &str,
        key: &str,
        value: Option<&Value>,
        mutation: &str,
    ) -> Result<AgentRow> {
        let agent = self.agent(id)?.ok_or_else(|| anyhow!("no such agent"))?;
        let mut config = agent.config.clone();
        let map = config
            .as_object_mut()
            .ok_or_else(|| anyhow!("that agent's settings can't be read"))?;
        match value {
            Some(e) if e.is_object() => {
                map.insert(key.into(), e.clone());
            }
            Some(_) => return Err(anyhow!("{key} is an object")),
            None => {
                map.remove(key);
            }
        }
        let now = now_utc();
        let conn = self.lock();
        conn.execute(
            "UPDATE agents SET config = ?2, updated_at = ?3 WHERE id = ?1",
            rusqlite::params![id, config.to_string(), now],
        )?;
        super::journal_row(&conn, actor, "agent", "agents", id, "update")?;
        record_mutation(
            &conn,
            actor,
            mutation,
            &format!("{mutation}:{id}:{now}"),
            &json!({"id": id, key: value}),
        )?;
        drop(conn);
        self.agent(id)?
            .ok_or_else(|| anyhow!("agent vanished after write"))
    }

    /// Record which Hearthloom key the agent reads with, and the NAME of
    /// the sealed secret holding its harness token (never the value).
    pub fn set_agent_credentials(
        &self,
        id: &str,
        key_id: Option<&str>,
        secret_name: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE agents SET key_id = COALESCE(?2, key_id), secret_name = COALESCE(?3, secret_name),
                 updated_at = ?4 WHERE id = ?1",
            rusqlite::params![id, key_id, secret_name, now_utc()],
        )?;
        Ok(())
    }

    /// Forget which key an agent reads with (its key was revoked: an
    /// agent cleared for none of the record holds none).
    pub fn clear_agent_key(&self, id: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE agents SET key_id = NULL, updated_at = ?2 WHERE id = ?1 AND key_id IS NOT NULL",
            rusqlite::params![id, now_utc()],
        )?;
        Ok(())
    }

    pub fn delete_agent(&self, actor: &Actor, id: &str) -> Result<Option<AgentRow>> {
        self.remove_agent(actor, id, true)
    }

    /// Forget an agent that moved to another node: its configuration goes,
    /// its governance row stays. The policy and clearance there belong to
    /// an agent that still exists, and a change the owner made here after
    /// the move was packed reaches the new host only on that row (the
    /// agents leg, by the clearance's own stamp).
    pub fn release_agent(&self, actor: &Actor, id: &str) -> Result<Option<AgentRow>> {
        self.remove_agent(actor, id, false)
    }

    fn remove_agent(
        &self,
        actor: &Actor,
        id: &str,
        with_governance: bool,
    ) -> Result<Option<AgentRow>> {
        let Some(agent) = self.agent(id)? else {
            return Ok(None);
        };
        let conn = self.lock();
        super::journal_row(&conn, actor, "agent", "agents", id, "delete")?;
        conn.execute("DELETE FROM agents WHERE id = ?1", [id])?;
        if with_governance {
            conn.execute("DELETE FROM governance WHERE id = ?1", [id])?;
            super::guidance::forget_all(&conn, actor, id)?;
        }
        record_mutation(
            &conn,
            actor,
            "agent_deleted",
            &format!("agent_deleted:{id}:{}", now_utc()),
            &json!({"id": id, "name": agent.name}),
        )?;
        Ok(Some(agent))
    }

    /* ————— governance ————— */

    fn policy_raw(&self, id: &str) -> Result<Option<Value>> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row("SELECT policy FROM governance WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(raw.and_then(|r| serde_json::from_str(&r).ok()))
    }

    /// The global policy (all-ask default when never set).
    pub fn global_policy(&self) -> Result<Policy> {
        Ok(self
            .policy_raw("global")?
            .map(|raw| parse_policy(&raw, &Policy::default(), false))
            .unwrap_or_default())
    }

    /// An agent's own override row, as stored (classes it changes only).
    pub fn agent_policy_overrides(&self, agent_id: &str) -> Result<Value> {
        Ok(self.policy_raw(agent_id)?.unwrap_or_else(|| json!({})))
    }

    /// What actually governs this agent: global, then its overrides.
    pub fn effective_policy(&self, agent_id: Option<&str>) -> Result<Policy> {
        let global = self.global_policy()?;
        match agent_id {
            Some(id) => Ok(match self.policy_raw(id)? {
                Some(raw) => parse_policy(&raw, &global, true),
                None => global,
            }),
            None => Ok(global),
        }
    }

    /// Save the global policy (`id = "global"`) or an agent's overrides.
    /// Returns the cleaned value as stored.
    pub fn set_policy(&self, actor: &Actor, id: &str, raw: &Value) -> Result<Value> {
        if id != "global" && self.agent(id)?.is_none() {
            return Err(anyhow!("no such agent"));
        }
        let stored = if id == "global" {
            serde_json::to_value(parse_policy(raw, &Policy::default(), false))?
        } else {
            // keep only the classes the agent changes, plus explicit rules
            let mut out = serde_json::Map::new();
            if let Some(modes) = raw.get("modes").and_then(|m| m.as_object()) {
                let clean: serde_json::Map<String, Value> = modes
                    .iter()
                    .filter(|(c, m)| {
                        ACTION_CLASSES.contains(&c.as_str())
                            && m.as_str().is_some_and(|m| MODES.contains(&m))
                    })
                    .map(|(c, m)| (c.clone(), m.clone()))
                    .collect();
                out.insert("modes".into(), Value::Object(clean));
            }
            if let Some(g) = raw.get("taint_guard").and_then(|g| g.as_bool()) {
                out.insert("taint_guard".into(), json!(g));
            }
            Value::Object(out)
        };
        let now = now_utc();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO governance (id, policy, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET policy = excluded.policy, updated_at = excluded.updated_at",
            rusqlite::params![id, stored.to_string(), now],
        )?;
        super::journal_row(&conn, actor, "governance", "governance", id, "update")?;
        record_mutation(
            &conn,
            actor,
            "governance_set",
            &format!("governance_set:{id}:{now}"),
            &json!({"id": id, "policy": stored}),
        )?;
        Ok(stored)
    }

    /* ————— tasks ————— */

    #[allow(clippy::too_many_arguments)]
    pub fn create_agent_task(
        &self,
        actor: &Actor,
        ask_id: Option<&str>,
        agent_id: Option<&str>,
        request: &str,
        brief: &str,
        classes: &[String],
        tainted: Option<&str>,
        sensitive: bool,
    ) -> Result<AgentTaskRow> {
        self.create_agent_task_labelled(
            actor,
            ask_id,
            agent_id,
            request,
            brief,
            classes,
            tainted,
            sensitive,
            &[],
            None,
            &[],
        )
    }

    /// `create_agent_task` with the labels of the outside text that
    /// tainted it, why its brief was cut back (if it was), and the labels
    /// of what the brief carries.
    #[allow(clippy::too_many_arguments)]
    pub fn create_agent_task_labelled(
        &self,
        actor: &Actor,
        ask_id: Option<&str>,
        agent_id: Option<&str>,
        request: &str,
        brief: &str,
        classes: &[String],
        tainted: Option<&str>,
        sensitive: bool,
        taint_labels: &[ContentLabel],
        brief_limited: Option<&str>,
        brief_labels: &[ContentLabel],
    ) -> Result<AgentTaskRow> {
        let new = NewAgentTask {
            ask_id,
            agent_id,
            request,
            brief,
            classes,
            tainted,
            sensitive,
            taint_labels,
            brief_limited,
            brief_labels,
        };
        let id = Self::insert_agent_task(&self.lock(), actor, &new)?;
        self.agent_task(&id)?
            .ok_or_else(|| anyhow!("task vanished after write"))
    }

    /// Its row, while the caller holds the store: what has to be true for the
    /// job to be made is asked there too. Returns its id.
    pub(super) fn insert_agent_task(
        conn: &Connection,
        actor: &Actor,
        new: &NewAgentTask<'_>,
    ) -> Result<String> {
        let classes: Vec<String> = (new.classes)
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
        let id = new_id("at");
        let now = now_utc();
        let brief: String = new.brief.chars().take(TASK_BRIEF_CHARS).collect();
        conn.execute(
            "INSERT INTO agent_tasks (id, ask_id, agent_id, request, brief, classes, tainted,
                 sensitive, status, created_at, updated_at, taint_labels, brief_limited,
                 brief_labels)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'proposed', ?9, ?9, ?10, ?11, ?12)",
            rusqlite::params![
                id,
                new.ask_id,
                new.agent_id,
                new.request.chars().take(4000).collect::<String>(),
                brief,
                json!(classes).to_string(),
                new.tainted,
                new.sensitive as i64,
                now,
                serde_json::to_string(&capped_labels(new.taint_labels))?,
                new.brief_limited,
                serde_json::to_string(&brief_labels_kept(new.brief_labels))?,
            ],
        )?;
        super::journal_row(conn, actor, "agent_task", "agent_tasks", &id, "create")?;
        Ok(id)
    }

    /// Replace a task's brief before it is handed over (the dispatch check
    /// cut it back): the new text, why, and the labels of what it carries
    /// now. Journaled; the stamp moves so the card on every node says so.
    pub fn set_agent_task_brief(
        &self,
        actor: &Actor,
        id: &str,
        brief: &str,
        brief_limited: Option<&str>,
        brief_labels: &[ContentLabel],
    ) -> Result<AgentTaskRow> {
        let conn = self.lock();
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET brief = ?2, brief_limited = ?3, brief_labels = ?4,
                     updated_at = {}
                 WHERE id = ?1",
                task_stamp_sql(5)
            ),
            rusqlite::params![
                id,
                brief.chars().take(TASK_BRIEF_CHARS).collect::<String>(),
                brief_limited,
                serde_json::to_string(&brief_labels_kept(brief_labels))?,
                now_utc(),
            ],
        )?;
        super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        drop(conn);
        self.agent_task(id)?.ok_or_else(|| anyhow!("no such task"))
    }

    /// Set the envelope a task runs under (`preset`) and the fetch task it
    /// takes its input from (`chain_from`), right after it is made.
    /// Journaled; the stamp moves so the other nodes get it.
    pub fn set_agent_task_chain(
        &self,
        actor: &Actor,
        id: &str,
        preset: Option<&str>,
        chain_from: Option<&str>,
    ) -> Result<AgentTaskRow> {
        if preset.is_some_and(|p| p != PRESET_FETCH) {
            return Err(anyhow!("unknown task preset {preset:?}"));
        }
        let conn = self.lock();
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET preset = ?2, chain_from = ?3, updated_at = {} WHERE id = ?1",
                task_stamp_sql(4)
            ),
            rusqlite::params![id, preset, chain_from, now_utc()],
        )?;
        super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        drop(conn);
        self.agent_task(id)?.ok_or_else(|| anyhow!("no such task"))
    }

    /// A run's report was filed in the vault only to keep it from agents
    /// (daemon `report_place`): not born of the vault, and matched by no
    /// privacy rule.
    pub fn set_agent_task_report_kept(&self, id: &str) -> Result<()> {
        self.lock().execute(
            &format!(
                "UPDATE agent_tasks SET report_kept = ?2, updated_at = {} WHERE id = ?1",
                task_stamp_sql(3)
            ),
            rusqlite::params![id, super::REPORT_KEPT_FROM_AGENTS, now_utc()],
        )?;
        Ok(())
    }

    /// How much of what the owner told its agent this run had in front of it
    /// (daemon `agents/memory.rs`): kept with the start, and again when the
    /// run starts again.
    pub fn set_agent_task_told(&self, id: &str, told: &Value) -> Result<()> {
        let told = (!told.is_null()).then(|| told.to_string());
        self.lock().execute(
            &format!(
                "UPDATE agent_tasks SET told = ?2, updated_at = {}
                 WHERE id = ?1 AND told IS NOT ?2",
                task_stamp_sql(3)
            ),
            rusqlite::params![id, told, now_utc()],
        )?;
        Ok(())
    }

    /// Record the labels of what a task brought back (each once).
    pub fn set_agent_task_output_labels(&self, id: &str, labels: &[ContentLabel]) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET output_labels = ?2, updated_at = {} WHERE id = ?1",
                task_stamp_sql(3)
            ),
            rusqlite::params![
                id,
                serde_json::to_string(&brief_labels_kept(labels))?,
                now_utc()
            ],
        )?;
        Ok(())
    }

    /// The tasks waiting for this fetch task's output.
    pub fn agent_tasks_chained_from(&self, fetch_id: &str) -> Result<Vec<AgentTaskRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS} FROM agent_tasks WHERE chain_from = ?1 ORDER BY created_at"
        ))?;
        let rows = stmt.query_map([fetch_id], row_to_task)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// CLAIM A CHAINED TASK TO HAND ITS FETCH ON, in one store operation —
    /// the run that finished the fetch, a report and the runner's tick can
    /// each catch up at once, and of passes that all saw it waiting only the
    /// one that claims it goes on: none decides it a second time, nor puts a
    /// task another queued or started back to proposed. Claimed only while
    /// it still waits (proposed, taking from a fetch, no dispatch decision —
    /// every decision leaves an approval) and no other pass holds it: the
    /// claim (`CHAIN_CLAIMED`, its note) stays until the decision is made
    /// (`clear_agent_task_note`), and one older than `CHAIN_CLAIM_SECS` —
    /// its pass stopped part way — is claimed again. True when this call
    /// claimed it.
    pub fn claim_chained_task(&self, actor: &Actor, id: &str) -> Result<bool> {
        let now = now_utc();
        let stale = (chrono::Utc::now() - chrono::Duration::seconds(CHAIN_CLAIM_SECS))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let conn = self.lock();
        let claimed = conn.execute(
            &format!(
                "UPDATE agent_tasks SET error = ?2, updated_at = {}
                 WHERE id = ?1 AND status = 'proposed' AND chain_from IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM agent_approvals a WHERE a.task_id = ?1)
                   AND (error IS NOT ?2 OR updated_at < ?4)",
                task_stamp_sql(3)
            ),
            rusqlite::params![id, CHAIN_CLAIMED, now, stale],
        )?;
        if claimed > 0 {
            super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        }
        Ok(claimed > 0)
    }

    /// Put a note on a task while it runs, and change nothing else. Whether it
    /// still runs is asked in the same statement: a stop made at that moment
    /// stands. True when the note is on it.
    pub fn note_running_agent_task(&self, actor: &Actor, id: &str, note: &str) -> Result<bool> {
        let conn = self.lock();
        let noted = conn.execute(
            &format!(
                "UPDATE agent_tasks SET error = ?2, updated_at = {}
                 WHERE id = ?1 AND status = 'running'",
                task_stamp_sql(3)
            ),
            rusqlite::params![id, note, now_utc()],
        )?;
        if noted > 0 {
            super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        }
        Ok(noted > 0)
    }

    /// Take a note off a task when it still carries that one (a chained
    /// task's claim, once it is decided): any other — a refusal's reason,
    /// the runner's — stays. Journaled; the stamp moves.
    pub fn clear_agent_task_note(&self, actor: &Actor, id: &str, note: &str) -> Result<()> {
        let conn = self.lock();
        let cleared = conn.execute(
            &format!(
                "UPDATE agent_tasks SET error = '', updated_at = {} WHERE id = ?1 AND error = ?2",
                task_stamp_sql(3)
            ),
            rusqlite::params![id, note, now_utc()],
        )?;
        if cleared > 0 {
            super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        }
        Ok(())
    }

    /// Chained tasks still waiting for their fetch (`proposed`, with a task
    /// to take from), oldest first, one page after `after` (created_at, id)
    /// — however many newer tasks there are.
    pub fn agent_tasks_waiting_on_chain(
        &self,
        after: Option<(&str, &str)>,
        limit: usize,
    ) -> Result<Vec<AgentTaskRow>> {
        let (at, id) = after.unwrap_or(("", ""));
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS} FROM agent_tasks
             WHERE status = 'proposed' AND chain_from IS NOT NULL
               AND (created_at > ?1 OR (created_at = ?1 AND id > ?2))
             ORDER BY created_at, id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(rusqlite::params![at, id, limit as i64], row_to_task)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// The harness a task's run STARTED on (kept when it starts, never
    /// changed by the agent's setting since). None: not started, or kept
    /// by no build that recorded it.
    pub fn agent_task_harness(&self, id: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .lock()
            .query_row("SELECT harness FROM agent_tasks WHERE id = ?1", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten()
            .filter(|h| !h.is_empty()))
    }

    pub fn agent_task(&self, id: &str) -> Result<Option<AgentTaskRow>> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {TASK_COLS} FROM agent_tasks WHERE id = ?1"),
            [id],
            row_to_task,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Newest first. `include_sensitive` false hides tasks born of a
    /// vault-open ask (the caller passes the vault state).
    pub fn agent_tasks(&self, limit: usize, include_sensitive: bool) -> Result<Vec<AgentTaskRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLS} FROM agent_tasks WHERE (?2 OR sensitive = 0)
             ORDER BY created_at DESC LIMIT ?1"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![limit as i64, include_sensitive],
            row_to_task,
        )?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Tasks cleared to run on an agent hosted by this node.
    pub fn queued_agent_tasks_for(&self, agent_ids: &[String]) -> Result<Vec<AgentTaskRow>> {
        Ok(self
            .agent_tasks(200, true)?
            .into_iter()
            .filter(|t| {
                t.status == "queued" && t.agent_id.as_ref().is_some_and(|a| agent_ids.contains(a))
            })
            .collect())
    }

    /// Move a task along. Only forward moves out of a final state are
    /// refused (a finished task never restarts).
    pub fn set_agent_task_status(
        &self,
        actor: &Actor,
        id: &str,
        status: &str,
        result: Option<&str>,
        error: Option<&str>,
        node: Option<&str>,
    ) -> Result<AgentTaskRow> {
        self.move_agent_task(actor, id, status, result, error, node, None)
    }

    /// A task's run begins on `harness`: the task moves to `running` and
    /// keeps the harness its run started on (`agent_tasks.harness` —
    /// store/owned.rs tells by it whether Hearthloom stops the run itself,
    /// whatever the agent is set to later). Kept as the run first starts;
    /// a task started again on another harness, or first started before
    /// harnesses were kept, keeps none (its harness can't be told). The
    /// runner starts a queued task with `start_agent_task`, which keeps the
    /// harness the same way and holds a standing order's run to its order.
    pub fn start_agent_task_run(
        &self,
        actor: &Actor,
        id: &str,
        harness: &str,
        error: Option<&str>,
        node: Option<&str>,
    ) -> Result<AgentTaskRow> {
        self.move_agent_task(actor, id, "running", None, error, node, Some(harness))
    }

    #[allow(clippy::too_many_arguments)]
    fn move_agent_task(
        &self,
        actor: &Actor,
        id: &str,
        status: &str,
        result: Option<&str>,
        error: Option<&str>,
        node: Option<&str>,
        harness: Option<&str>,
    ) -> Result<AgentTaskRow> {
        if !TASK_STATUSES.contains(&status) {
            return Err(anyhow!("unknown task status {status:?}"));
        }
        let now = now_utc();
        let mut held = self.lock();
        let conn = held.transaction()?;
        // asked under the lock it is written under: an end made meanwhile
        // stands
        let (before, agent): (String, Option<String>) = conn
            .query_row(
                "SELECT status, agent_id FROM agent_tasks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("no such task"))?;
        if TASK_ENDED.contains(&before.as_str()) && before != status {
            return Err(anyhow!("that task already ended ({before})"));
        }
        let under = clearance_under(&conn, agent.as_deref())?;
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET status = ?2, result = COALESCE(?3, result),
                     error = COALESCE(?4, error), updated_at = {},
                     clearance_at = CASE WHEN ?2 = 'running' AND started_at IS NULL
                         THEN ?7 ELSE clearance_at END,
                     started_at = CASE WHEN ?2 = 'running' AND started_at IS NULL THEN ?5 ELSE started_at END,
                     finished_at = CASE WHEN ?2 IN ('done','failed','cancelled','refused') THEN ?5 ELSE finished_at END,
                     node = COALESCE(?6, node),
                     harness = CASE WHEN ?2 <> 'running' THEN harness
                                    WHEN started_at IS NULL THEN ?8
                                    WHEN harness = ?8 THEN harness
                                    ELSE NULL END
                 WHERE id = ?1",
                task_stamp_sql(5)
            ),
            rusqlite::params![id, status, result, error, now, node, under, harness],
        )?;
        super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        super::agent_log::log_task(&conn, actor, id, &before)?;
        conn.commit()?;
        drop(held);
        self.agent_task(id)?
            .ok_or_else(|| anyhow!("task vanished after write"))
    }

    /// START A QUEUED TASK HERE: queued → running, in one store operation —
    /// so two starts of one task run it once, and nothing that switches an
    /// order off passes it. A run of a standing order starts only while its
    /// order STANDS for this node (on, its agent's, hosted here, named here
    /// by the agent directory) and was made in the generation it is in now
    /// (`orders::ORDER_GEN`: this host, since it was last switched on). One
    /// whose order runs on another node is left alone (`NotHere`); one whose
    /// order was paused, deleted or given to another agent, or that was made
    /// in another generation of it (on another host, or before it was last
    /// switched on), or whose order has another run open (made here while
    /// this one came from another node), is cancelled, saying why — a run
    /// never continues on another node, nor across a pause, nor beside
    /// another. Any other task starts only where the directory doesn't say
    /// its agent lives elsewhere or is leaving (`NotHere`, left queued: a
    /// move marks the agent leaving first, then checks nothing of it runs).
    /// No task of an agent starts while a bundle of it this node handed out
    /// is still out (`MOVES_OUT_KEY`, node-local: no copy a peer sends back
    /// undoes it; kept after the agent is forgotten here, until it is taken
    /// back) — `NotHere`, left queued.
    /// `node_id` this node's id (the order's host), `node` its name (shown
    /// on the task). `clear_waiting` clears a waiting note. `harness` is
    /// what this run starts on, kept as `start_agent_task_run` keeps it
    /// (`agent_tasks.harness`: as the run first starts; a task started again
    /// on another harness keeps none) — store/owned.rs tells by it whether
    /// Hearthloom stops the run itself.
    pub fn start_agent_task(
        &self,
        actor: &Actor,
        id: &str,
        node_id: &str,
        node: &str,
        clear_waiting: bool,
        harness: &str,
    ) -> Result<TaskStart> {
        let now = now_utc();
        let mut held = self.lock();
        let conn = held.transaction()?;
        let Some((status, agent, order, made_in)) = conn
            .query_row(
                "SELECT status, agent_id, order_id, order_gen FROM agent_tasks WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(TaskStart::NotQueued);
        };
        if status != "queued" {
            return Ok(TaskStart::NotQueued);
        }
        // A MOVE OF ITS AGENT IS OUT FROM HERE: nothing of it starts, a
        // standing order's run or any other — left queued, it follows the
        // agent. Read from this node's own record of the bundles it handed
        // out (`MOVES_OUT_KEY`, written before the entry says leaving),
        // never from the directory alone: a peer can send back a live copy
        // of this node's entry under the leaving entry's stamp, and the
        // directory's tie goes to the live one. A list that can't be read
        // counts as one out.
        if let Some(agent) = &agent {
            let moving = conn
                .query_row(
                    "SELECT 1 FROM consolidation_state WHERE key = ?1 AND value != '[]'",
                    [format!("{MOVES_OUT_KEY}{agent}")],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if moving {
                return Ok(TaskStart::NotHere);
            }
            // ITS AGENT IS STOPPED (v80, store/supervision.rs): nothing of it
            // starts, here or anywhere — cancelled, saying why, in this same
            // store operation, so no start passes a stop. One that arrived
            // queued from a node that doesn't know the stop lands here.
            if super::supervision::stopped_in(&conn, agent)? {
                let why = super::supervision::STOPPED_WHY;
                conn.execute(
                    &format!(
                        "UPDATE agent_tasks SET status = 'cancelled', error = ?2,
                             updated_at = {}, finished_at = ?3
                         WHERE id = ?1 AND status = 'queued'",
                        task_stamp_sql(3)
                    ),
                    rusqlite::params![id, why, now],
                )?;
                super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
                super::agent_log::log_task(&conn, actor, id, "queued")?;
                conn.commit()?;
                return Ok(TaskStart::Cancelled(why));
            }
        }
        if let Some(order) = &order {
            let held: Option<(String, bool, Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT agent_id, enabled, host, resumed_at FROM orders WHERE id = ?1",
                    [order],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let named_here = conn
                .query_row(
                    "SELECT 1 FROM agent_directory
                     WHERE agent_id = ?1 AND node_id = ?2 AND removed = 0",
                    rusqlite::params![agent, node_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            // runs elsewhere: nothing here (no write — this node may hold a
            // copy of an agent that moved, and its host runs it)
            if held
                .as_ref()
                .is_some_and(|(owner_agent, enabled, host, _)| {
                    *enabled
                        && Some(owner_agent) == agent.as_ref()
                        && (host.as_deref() != Some(node_id) || !named_here)
                })
            {
                return Ok(TaskStart::NotHere);
            }
            let why = match held {
                None => Some("its standing order was deleted"),
                Some((owner_agent, ..)) if Some(&owner_agent) != agent.as_ref() => {
                    Some("its standing order now belongs to another agent")
                }
                Some((_, false, ..)) => Some("its standing order was paused"),
                // made in another generation of the order (on another host,
                // or before it was last resumed): known by the generation it
                // keeps, never by comparing clocks — a node's clock can be
                // ahead of another's, and stamps have whole seconds
                Some((_, true, host, since))
                    if made_in.is_none()
                        || made_in
                            != super::orders::order_gen(host.as_deref(), since.as_deref()) =>
                {
                    Some("it was made before its standing order was last resumed")
                }
                Some(_) => None,
            };
            // NEVER A SECOND RUN BEHIND AN OPEN ONE: another run of the order
            // that is open (`orders::open_runs_sql`) — one made here while
            // this one came from another node, say — keeps this one from
            // starting, for good
            let why = match why {
                Some(why) => Some(why),
                None => conn
                    .query_row(
                        &super::orders::open_runs_sql(" AND t.id != ?2 LIMIT 1"),
                        rusqlite::params![order, id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .map(|_| "another run of its standing order hasn't finished"),
            };
            if let Some(why) = why {
                conn.execute(
                    &format!(
                        "UPDATE agent_tasks SET status = 'cancelled', error = ?2,
                             updated_at = {}, finished_at = ?3
                         WHERE id = ?1 AND status = 'queued'",
                        task_stamp_sql(3)
                    ),
                    rusqlite::params![id, why, now],
                )?;
                super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
                super::agent_log::log_task(&conn, actor, id, "queued")?;
                conn.commit()?;
                return Ok(TaskStart::Cancelled(why));
            }
        } else if let Some(agent) = &agent {
            // ANY OTHER TASK starts only where the directory doesn't say its
            // agent lives elsewhere or is leaving (a move marks the agent
            // leaving before it checks that nothing of it runs — `pack`):
            // left queued, it follows the agent
            let elsewhere = conn
                .query_row(
                    "SELECT 1 FROM agent_directory
                     WHERE agent_id = ?1 AND (node_id != ?2 OR removed != 0)",
                    rusqlite::params![agent, node_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if elsewhere {
                return Ok(TaskStart::NotHere);
            }
        }
        let under = clearance_under(&conn, agent.as_deref())?;
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET status = 'running', updated_at = {},
                     error = CASE WHEN ?3 THEN '' ELSE error END,
                     clearance_at = CASE WHEN started_at IS NULL THEN ?5 ELSE clearance_at END,
                     harness = CASE WHEN started_at IS NULL THEN ?6
                                    WHEN harness = ?6 THEN harness
                                    ELSE NULL END,
                     started_at = COALESCE(started_at, ?2), node = ?4
                 WHERE id = ?1 AND status = 'queued'",
                task_stamp_sql(2)
            ),
            rusqlite::params![id, now, clear_waiting, node, under, harness],
        )?;
        super::journal_row(&conn, actor, "agent_task", "agent_tasks", id, "update")?;
        super::agent_log::log_task(&conn, actor, id, "queued")?;
        conn.commit()?;
        drop(held);
        Ok(match self.agent_task(id)? {
            Some(task) => TaskStart::Started(Box::new(task)),
            None => TaskStart::NotQueued,
        })
    }

    /// Mark a task as having read content the owner didn't write, part-way
    /// through its run. The first reason stays (later approvals quote it);
    /// an already tainted task keeps its reason. True when this call
    /// tainted it. The label of what was read is recorded either way
    /// (`taint_labels`, each once, at most `MAX_TAINT_LABELS`): the reason
    /// says why approvals ask, the labels say what came in. The stamp
    /// moves so the change reaches the other nodes. `decide` reads only
    /// `tainted`, so a label changes no decision.
    pub fn taint_agent_task(
        &self,
        id: &str,
        why: &str,
        label: Option<&ContentLabel>,
    ) -> Result<bool> {
        let conn = self.lock();
        let tainted = conn.execute(
            &format!(
                "UPDATE agent_tasks SET tainted = ?2, updated_at = {}
                 WHERE id = ?1 AND (tainted IS NULL OR tainted = '')",
                task_touch_sql(3)
            ),
            rusqlite::params![id, why, now_utc()],
        )? > 0;
        if let Some(label) = label {
            let current: Option<String> = conn
                .query_row(
                    "SELECT taint_labels FROM agent_tasks WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(current) = current {
                let mut labels: Vec<ContentLabel> =
                    serde_json::from_str(&current).unwrap_or_default();
                if !labels.contains(label) && labels.len() < MAX_TAINT_LABELS {
                    labels.push(label.clone());
                    conn.execute(
                        &format!(
                            "UPDATE agent_tasks SET taint_labels = ?2, updated_at = {}
                             WHERE id = ?1",
                            task_touch_sql(3)
                        ),
                        rusqlite::params![id, serde_json::to_string(&labels)?, now_utc()],
                    )?;
                }
            }
        }
        Ok(tainted)
    }

    /// Record what a task read that BINDS what it writes next without
    /// tainting it — what a board holds (`BOARD_WORDS`, v79): kept with its
    /// taint labels (each once), which every message and entry it writes
    /// carries (daemon `coordination::writer_taint`) and which file its
    /// report in the vault (`report_place`). `tainted` is left as it is.
    /// Past `MAX_TAINT_LABELS` plus a clearance's most boards it fails, and
    /// the caller hands nothing over: what a task read is never left
    /// unrecorded. True when the label was added (false: it was there).
    pub fn label_agent_task(&self, id: &str, label: &ContentLabel) -> Result<bool> {
        let conn = self.lock();
        let current: String = conn
            .query_row(
                "SELECT taint_labels FROM agent_tasks WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| anyhow!("no such task"))?;
        let mut labels: Vec<ContentLabel> = serde_json::from_str(&current)
            .map_err(|_| anyhow!("the task's labels can't be read"))?;
        if labels.contains(label) {
            return Ok(false);
        }
        if labels.len() >= MAX_TAINT_LABELS + 64 {
            return Err(anyhow!("the task has read more than it can record"));
        }
        labels.push(label.clone());
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET taint_labels = ?2, updated_at = {} WHERE id = ?1",
                task_touch_sql(3)
            ),
            rusqlite::params![id, serde_json::to_string(&labels)?, now_utc()],
        )?;
        Ok(true)
    }

    /// Note one more outside thing a task read (`inputs`, capped at 200).
    pub fn add_agent_task_input(&self, id: &str, what: &str, tool: &str) -> Result<()> {
        self.append_task_log(
            id,
            "inputs",
            &json!({"what": what, "tool": tool, "at": now_utc()}),
        )
    }

    /// Note something a task wrote (`outputs`, capped at 200).
    pub fn add_agent_task_output(&self, id: &str, kind: &str, written: &str) -> Result<()> {
        self.append_task_log(
            id,
            "outputs",
            &json!({"kind": kind, "id": written, "at": now_utc()}),
        )
    }

    fn append_task_log(&self, id: &str, column: &str, entry: &Value) -> Result<()> {
        append_task_log_in(&self.lock(), id, column, entry)
    }
}

/// Append one entry to a task's `inputs` or `outputs` (capped at 200), on a
/// connection the caller holds.
fn append_task_log_in(
    conn: &rusqlite::Connection,
    id: &str,
    column: &str,
    entry: &Value,
) -> Result<()> {
    debug_assert!(column == "inputs" || column == "outputs");
    conn.execute(
        &format!(
            "UPDATE agent_tasks SET {column} = json_insert({column}, '$[#]', json(?2)),
                 updated_at = {stamp}
             WHERE id = ?1 AND json_array_length({column}) < 200",
            stamp = task_touch_sql(3)
        ),
        rusqlite::params![id, entry.to_string(), now_utc()],
    )?;
    Ok(())
}

impl Store {
    /// The task whose outputs include this id (a proposal, a note), if any.
    pub fn agent_task_that_wrote(&self, written: &str) -> Result<Option<String>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT t.id FROM agent_tasks t, json_each(t.outputs) o
             WHERE json_extract(o.value, '$.id') = ?1 LIMIT 1",
            [written],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// The ids of the tasks an agent is running right now.
    pub fn running_agent_tasks(&self, agent_id: &str) -> Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT id FROM agent_tasks WHERE agent_id = ?1 AND status = 'running'")?;
        let rows = stmt.query_map([agent_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Count one more action against the task's limit; returns the count.
    pub fn bump_agent_task_actions(&self, id: &str) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            &format!(
                "UPDATE agent_tasks SET actions = actions + 1, updated_at = {} WHERE id = ?1",
                task_touch_sql(2)
            ),
            rusqlite::params![id, now_utc()],
        )?;
        Ok(
            conn.query_row("SELECT actions FROM agent_tasks WHERE id = ?1", [id], |r| {
                r.get(0)
            })?,
        )
    }

    /// Tasks that started running in the last 24 hours (the daily limit).
    pub fn agent_tasks_started_today(&self) -> Result<i64> {
        let since = (chrono::Utc::now() - chrono::Duration::hours(24))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM agent_tasks WHERE started_at IS NOT NULL AND started_at > ?1",
            [since],
            |r| r.get(0),
        )?)
    }

    /* ————— approvals ————— */

    #[allow(clippy::too_many_arguments)]
    pub fn add_approval(
        &self,
        task_id: &str,
        kind: &str,
        class: Option<&str>,
        summary: &str,
        detail: &Value,
        status: &str,
        decided_by: Option<&str>,
    ) -> Result<String> {
        if !["dispatch", "tool"].contains(&kind) {
            return Err(anyhow!("approval kind must be dispatch|tool"));
        }
        let id = new_id("ap");
        let now = now_utc();
        let decided_at = (status != "pending").then(|| now.clone());
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        conn.execute(
            "INSERT INTO agent_approvals (id, task_id, kind, class, summary, detail, status,
                 decided_by, decided_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            rusqlite::params![
                id,
                task_id,
                kind,
                class,
                summary.chars().take(500).collect::<String>(),
                fit_detail(detail),
                status,
                decided_by,
                decided_at,
                now,
            ],
        )?;
        let actor = Actor::new(decided_by.unwrap_or("system:governance"));
        super::journal_row(
            &conn,
            &actor,
            "agent_approval",
            "agent_approvals",
            &id,
            "create",
        )?;
        if status == "pending" {
            let text = super::agent_log::approval_words(kind, summary, detail);
            super::agent_log::log_approval(&conn, &actor, task_id, &id, text, &now)?;
        }
        conn.commit()?;
        Ok(id)
    }

    pub fn approval(&self, id: &str) -> Result<Option<Value>> {
        Ok(self
            .approvals_where("a.id = ?1", &[id], 1)?
            .into_iter()
            .next())
    }

    /// Pending approvals, newest first, each with its task's request.
    pub fn pending_approvals(&self, include_sensitive: bool) -> Result<Vec<Value>> {
        Ok(self.pending_approvals_page(include_sensitive, 100)?.0)
    }

    /// A PAGE OF THE PENDING APPROVALS THE VIEWER MAY SEE, AND HOW MANY THERE
    /// ARE IN ALL, of every task: those of a task born of a vault-open ask
    /// only with `include_sensitive`, left out BEFORE the limit (never
    /// filtered after it, so hidden ones never stand in for those after
    /// them), the newest `limit` listed and every one counted. For the
    /// digest, whose counts are every item; the roster's cards, agent by agent,
    /// read `pending_approvals_by_agent`.
    pub fn pending_approvals_page(
        &self,
        include_sensitive: bool,
        limit: usize,
    ) -> Result<(Vec<Value>, usize)> {
        self.pending_approvals_window(include_sensitive, limit, 0)
    }

    pub fn pending_approvals_window(
        &self,
        include_sensitive: bool,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<Value>, usize)> {
        let seen = pending_seen(include_sensitive);
        let clause = format!("a.status = 'pending'{seen}");
        let rows = self.approvals_where_offset(&clause, &[], limit, offset, include_sensitive)?;
        let total: i64 = self.lock().query_row(
            &format!(
                "SELECT COUNT(*) FROM agent_approvals a LEFT JOIN agent_tasks t ON t.id = a.task_id
                 WHERE {clause}"
            ),
            [],
            |r| r.get(0),
        )?;
        Ok((rows, total.max(0) as usize))
    }

    pub fn task_approvals(&self, task_id: &str) -> Result<Vec<Value>> {
        self.approvals_where("a.task_id = ?1", &[task_id], 500)
    }

    /// THE PENDING APPROVALS THE VIEWER MAY SEE, AGENT BY AGENT — the
    /// roster's read for every card at once: each agent's newest
    /// `per_agent` and how many it has in all (`pending_approvals_page`'s
    /// rule for a task of a vault-open ask), from ONE walk of the pending
    /// approvals (`approvals_by_agent_sql`) — never a read per agent, each
    /// of which walked the whole backlog again. An approval whose task isn't
    /// here belongs to no agent's card.
    pub fn pending_approvals_by_agent(
        &self,
        include_sensitive: bool,
        per_agent: usize,
    ) -> Result<std::collections::HashMap<String, (Vec<Value>, usize)>> {
        let seen = pending_seen(include_sensitive);
        let conn = self.lock();
        let mut stmt = conn.prepare(&approvals_by_agent_sql(seen))?;
        let rows = stmt.query_map([per_agent as i64], |row| {
            let mut card = row_to_approval(row)?;
            close_brief(&mut card, include_sensitive);
            Ok((card, row.get::<_, i64>("total")?))
        })?;
        let mut out: std::collections::HashMap<String, (Vec<Value>, usize)> =
            std::collections::HashMap::new();
        for row in rows {
            let (approval, total) = row?;
            let Some(agent) = approval["agent_id"].as_str().map(String::from) else {
                continue;
            };
            out.entry(agent)
                .or_insert_with(|| (Vec::new(), total.max(0) as usize))
                .0
                .push(approval);
        }
        Ok(out)
    }

    /// HOW MANY APPROVALS OF ONE AGENT'S TASKS WAIT FOR THE VIEWER'S OK, by
    /// kind: (tasks to start, actions to allow) — every one counted, none
    /// listed (Ask's `agent` handle). The viewer's rule for a task of a
    /// vault-open ask (`pending_seen`, as the roster's and the digest's
    /// reads) applies BEFORE the count; a page's limit never bounds the
    /// count. One statement, searching
    /// the agent's tasks by their index.
    pub fn pending_approval_counts(
        &self,
        agent_id: &str,
        include_sensitive: bool,
    ) -> Result<(usize, usize)> {
        let conn = self.lock();
        let (starts, all): (i64, i64) = conn.query_row(
            &pending_counts_of_agent_sql(pending_seen(include_sensitive)),
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((starts.max(0) as usize, (all - starts).max(0) as usize))
    }

    fn approvals_where(&self, clause: &str, params: &[&str], limit: usize) -> Result<Vec<Value>> {
        self.approvals_where_offset(clause, params, limit, 0, self.private_visible())
    }

    fn approvals_where_offset(
        &self,
        clause: &str,
        params: &[&str],
        limit: usize,
        offset: usize,
        open: bool,
    ) -> Result<Vec<Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {}
             FROM agent_approvals a LEFT JOIN agent_tasks t ON t.id = a.task_id
             WHERE {clause} ORDER BY a.created_at DESC, a.id DESC LIMIT {limit} OFFSET {offset}",
            approval_cols()
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
            let mut card = row_to_approval(row)?;
            close_brief(&mut card, open);
            Ok(card)
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Decide a pending approval. A decided one is never re-decided.
    pub fn decide_approval(&self, id: &str, approve: bool, by: &str) -> Result<Value> {
        let now = now_utc();
        let conn = self.lock();
        if approve {
            let detail: Option<String> = conn
                .query_row(
                    "SELECT detail FROM agent_approvals WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if let Some(detail) = detail {
                let parsed: Value = serde_json::from_str(&detail)
                    .map_err(|_| anyhow!("the approval input cannot be read; decline it"))?;
                if parsed.get("input_chars").is_some() {
                    return Err(anyhow!(
                        "the approval input is incomplete; decline it and request a smaller action"
                    ));
                }
            }
        }
        let changed = conn.execute(
            "UPDATE agent_approvals SET status = ?2, decided_by = ?3, decided_at = ?4, updated_at = ?4
             WHERE id = ?1 AND status = 'pending'",
            rusqlite::params![id, if approve { "approved" } else { "denied" }, by, now],
        )?;
        if changed == 0 {
            return Err(anyhow!(
                "that approval was already decided or doesn't exist"
            ));
        }
        super::journal_row(
            &conn,
            &Actor::new(by),
            "agent_approval",
            "agent_approvals",
            id,
            "update",
        )?;
        drop(conn);
        self.approval(id)?
            .ok_or_else(|| anyhow!("approval vanished"))
    }

    /* ————— the agent directory (v56): which node hosts which agent ————— */

    /// Publish (or tombstone, `removed`) this node's entry for an agent.
    /// Only the hosting node writes an agent's entry.
    pub fn publish_agent(
        &self,
        agent: &AgentRow,
        node_id: &str,
        node_name: &str,
        removed: bool,
    ) -> Result<()> {
        let conn = self.lock();
        publish_on(&conn, agent, node_id, node_name, removed)
    }

    /// Publish this node's entry naming it the agent's host, with node-local
    /// state rows (`consolidation_state`) written in the same transaction:
    /// a move's record of the stays this node took the agent from is never
    /// on disk without the entry, nor the entry without it (`unpack`).
    pub fn publish_agent_recording(
        &self,
        agent: &AgentRow,
        node_id: &str,
        node_name: &str,
        state: &[(String, String)],
    ) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        for (key, value) in state {
            tx.execute(
                "INSERT INTO consolidation_state (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )?;
        }
        publish_on(&tx, agent, node_id, node_name, false)?;
        tx.commit()?;
        Ok(())
    }

    /// Publish this node's entry for an agent only where the directory
    /// names this node for it — never over another node's entry, nor over
    /// this node's own `removed` one unless `over_removed`. A node that
    /// packed an agent for a move (its entry `removed`) never names itself
    /// again on its own (a restart, a rename, an edit): only by taking the
    /// agent back (`publish_agent` in `unpack`) or a definite refusal of
    /// the move (`over_removed`). True when it wrote.
    pub fn publish_agent_here(
        &self,
        agent: &AgentRow,
        node_id: &str,
        node_name: &str,
        removed: bool,
        over_removed: bool,
    ) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "INSERT INTO agent_directory (agent_id, node_id, node_name, name, harness, enabled, removed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(agent_id) DO UPDATE SET node_name = excluded.node_name,
                 name = excluded.name, harness = excluded.harness, enabled = excluded.enabled,
                 removed = excluded.removed, updated_at = excluded.updated_at
             WHERE agent_directory.node_id = excluded.node_id
               AND (?9 OR agent_directory.removed = 0)",
            rusqlite::params![agent.id, node_id, node_name, agent.name, agent.harness,
                agent.enabled as i64, removed as i64, now_utc(), over_removed],
        )? > 0)
    }

    /// The directory's entry for one agent: the node id that hosts it, or
    /// None (no entry, or one saying it was removed or is leaving).
    pub fn agent_host_node(&self, agent_id: &str) -> Result<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT node_id FROM agent_directory WHERE agent_id = ?1 AND removed = 0",
                [agent_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Every live agent on every node, as AgentRow-shaped entries (config
    /// empty — configuration never leaves its node) plus where it runs.
    pub fn agent_directory(&self) -> Result<Vec<(AgentRow, String, String)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT agent_id, name, harness, enabled, node_id, node_name, updated_at
             FROM agent_directory WHERE removed = 0 ORDER BY name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                AgentRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    harness: row.get(2)?,
                    config: json!({}),
                    secret_name: None,
                    key_id: None,
                    enabled: row.get::<_, i64>(3)? != 0,
                    created_at: row.get(6)?,
                    updated_at: row.get(6)?,
                },
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Install an agent arriving from another node under its SAME id (so
    /// its queued tasks follow it). Config only; secrets are the caller's.
    pub fn adopt_agent(&self, actor: &Actor, agent: &AgentRow) -> Result<AgentRow> {
        if !HARNESSES.contains(&agent.harness.as_str()) {
            return Err(anyhow!("unknown harness {:?}", agent.harness));
        }
        let now = now_utc();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO agents (id, name, harness, config, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, harness = excluded.harness,
                 config = excluded.config, enabled = excluded.enabled, updated_at = excluded.updated_at,
                 key_id = NULL",
            // the envelope travels with it: a move never widens what it may
            // do (the daemon checks it against this node first — `unpack`)
            rusqlite::params![agent.id, agent.name, agent.harness,
                with_envelope(clean_config(&agent.config), &agent.config).to_string(),
                agent.enabled as i64, now],
        )?;
        super::journal_row(&conn, actor, "agent", "agents", &agent.id, "update")?;
        record_mutation(
            &conn,
            actor,
            "agent_adopted",
            &format!("agent_adopted:{}:{now}", agent.id),
            &json!({"id": agent.id, "name": agent.name}),
        )?;
        drop(conn);
        self.agent(&agent.id)?
            .ok_or_else(|| anyhow!("agent vanished after adopt"))
    }

    /* ————— nodes (v58) ————— */

    /// Publish this node's own row (called every sync cycle).
    pub fn publish_node(
        &self,
        node_id: &str,
        name: &str,
        kind: &str,
        roles: &Value,
        version: &str,
    ) -> Result<()> {
        let now = now_utc();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO nodes (node_id, name, kind, roles, version, last_seen, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT(node_id) DO UPDATE SET name = excluded.name, kind = excluded.kind,
                 roles = excluded.roles, version = excluded.version, last_seen = excluded.last_seen,
                 updated_at = excluded.updated_at",
            rusqlite::params![node_id, name, kind, roles.to_string(), version, now],
        )?;
        Ok(())
    }

    /// Every node this person has, newest contact first.
    pub fn nodes(&self) -> Result<Vec<Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT node_id, name, kind, roles, version, last_seen FROM nodes ORDER BY last_seen DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(json!({
                "node_id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "roles": serde_json::from_str::<Value>(&row.get::<_, String>(3)?).unwrap_or_else(|_| json!({})),
                "version": row.get::<_, Option<String>>(4)?,
                "last_seen": row.get::<_, String>(5)?,
            }))
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /* ————— peer sync: policy, tasks, approvals, directory (not agents) ————— */

    pub fn agents_sync_export(&self, since: &str) -> Result<Value> {
        let conn = self.lock();
        let rows_of = |sql: &str, arg: &str| -> Result<Vec<Value>> {
            let mut stmt = conn.prepare(sql)?;
            let cols: Vec<String> = stmt.column_names().map(String::from).collect();
            let rows = stmt.query_map([arg], |row| {
                let mut obj = serde_json::Map::new();
                for (i, c) in cols.iter().enumerate() {
                    let v: rusqlite::types::Value = row.get(i)?;
                    obj.insert(
                        c.clone(),
                        match v {
                            rusqlite::types::Value::Null => Value::Null,
                            rusqlite::types::Value::Integer(n) => json!(n),
                            rusqlite::types::Value::Real(f) => json!(f),
                            rusqlite::types::Value::Text(t) => json!(t),
                            rusqlite::types::Value::Blob(_) => Value::Null,
                        },
                    );
                }
                Ok(Value::Object(obj))
            })?;
            rows.collect::<std::result::Result<_, _>>()
                .map_err(Into::into)
        };
        let dump = |table: &str| -> Result<Vec<Value>> {
            rows_of(
                &format!("SELECT * FROM {table} WHERE synced_at > ?1 ORDER BY synced_at LIMIT 500"),
                since,
            )
        };
        let mut governance = dump("governance")?;
        let tasks = dump("agent_tasks")?;
        let approvals = dump("agent_approvals")?;
        let directory = dump("agent_directory")?;
        let nodes = dump("nodes")?;
        // the smallest end among full pages (more to come there), else the largest
        let mut full_ends = Vec::new();
        let mut ends = Vec::new();
        for (table, rows) in [
            ("governance", &governance),
            ("agent_tasks", &tasks),
            ("agent_approvals", &approvals),
            ("agent_directory", &directory),
            ("nodes", &nodes),
        ] {
            let end = super::page_cursor(
                &conn,
                "synced_at",
                &format!("FROM {table} WHERE synced_at > ?1"),
                since,
                500,
            )?;
            if rows.len() >= 500 {
                full_ends.push(end.clone());
            }
            ends.push(end);
        }
        let next = full_ends
            .into_iter()
            .min()
            .or_else(|| ends.into_iter().max())
            .unwrap_or_else(|| since.to_string());
        // A charter a node whose clock is behind may not take yet rides
        // every page, outside the cursor, until a day past its stamp
        // (`charters::sends_again`): the page that first carried it may be
        // behind that node's cursor already.
        let id_of = |row: &Value| row.get("id").and_then(|v| v.as_str()).map(String::from);
        let mut sent: std::collections::HashSet<String> =
            governance.iter().filter_map(id_of).collect();
        // So does a STOP (v80, store/supervision.rs), by the same rule on its
        // own stamp: a node that couldn't take it yet must not keep running
        // the agent once its cursor is past the page that carried it. And
        // what an agent can SEE (v87, store/sees.rs): a kind turned off must
        // reach every node.
        for row in rows_of(
            "SELECT * FROM governance
             WHERE (charter IS NOT NULL AND charter_at > ?1)
                OR (stop IS NOT NULL AND stop_at > ?1)
                OR (sees IS NOT NULL AND sees_at > ?1)
                OR (comms IS NOT NULL AND comms_at > ?1)
             ORDER BY id",
            &super::charters::sends_again_after(),
        )? {
            let stamp = |c: &str| {
                row.get(c)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let again = super::charters::sends_again(&stamp("charter_at"))
                || super::charters::sends_again(&stamp("stop_at"))
                || super::charters::sends_again(&stamp("sees_at"))
                || super::charters::sends_again(&stamp("comms_at"));
            if again && id_of(&row).is_some_and(|id| sent.insert(id)) {
                governance.push(row);
            }
        }
        Ok(
            json!({"governance": governance, "tasks": tasks, "approvals": approvals,
                  "directory": directory, "nodes": nodes, "next": next}),
        )
    }

    /// Last-writer-wins by `updated_at`, per row — except an agent's
    /// clearance, charter, stop, what it can see and how it communicates,
    /// each by its own stamp (`clearance_at`, `charter_at`, `stop_at`,
    /// `sees_at`, `comms_at`). A decided approval is never reopened by a stale
    /// pending copy (its stamp is newer).
    pub fn agents_sync_apply(&self, batch: &Value) -> Result<usize> {
        const TABLES: &[(&str, &str, &[&str])] = &[
            // the clearance and the charter beside the policy each have a
            // stamp of their own and are applied apart, below
            // (`clearance_lww`, `charter_lww`)
            ("governance", "governance", &["id", "policy", "updated_at"]),
            (
                "nodes",
                "nodes",
                &[
                    "node_id",
                    "name",
                    "kind",
                    "roles",
                    "version",
                    "last_seen",
                    "updated_at",
                ],
            ),
            (
                "directory",
                "agent_directory",
                &[
                    "agent_id",
                    "node_id",
                    "node_name",
                    "name",
                    "harness",
                    "enabled",
                    "removed",
                    "updated_at",
                ],
            ),
            (
                "tasks",
                "agent_tasks",
                &[
                    "id",
                    "ask_id",
                    "agent_id",
                    "request",
                    "brief",
                    "classes",
                    "tainted",
                    "sensitive",
                    "status",
                    "result",
                    "error",
                    "node",
                    "actions",
                    "created_at",
                    "updated_at",
                    "started_at",
                    "finished_at",
                    "inputs",
                    "outputs",
                    "harness",
                    "taint_labels",
                    "brief_limited",
                    "brief_labels",
                    "preset",
                    "chain_from",
                    "output_labels",
                    "order_id",
                    "order_slot",
                    "clearance_at",
                    "order_gen",
                    "held_writes",
                    "recipe",
                    "checks",
                    "check_results",
                    "report_kept",
                    "told",
                ],
            ),
            (
                "approvals",
                "agent_approvals",
                &[
                    "id",
                    "task_id",
                    "kind",
                    "class",
                    "summary",
                    "detail",
                    "status",
                    "decided_by",
                    "decided_at",
                    "created_at",
                    "updated_at",
                ],
            ),
        ];
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut applied = 0usize;
        for (key, table, cols) in TABLES {
            for row in batch
                .get(*key)
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let key_col = cols[0]; // `id`, or `agent_id` for the directory
                if row.get(key_col).and_then(|v| v.as_str()).is_none()
                    || row.get("updated_at").and_then(|v| v.as_str()).is_none()
                {
                    continue;
                }
                // Only the columns the sender sent (wire-compat per field):
                // a peer from before a column existed leaves it as it is
                // here — an older node's policy change must not wipe an
                // agent's clearance back to the default — and a new row
                // takes the column's default. Except a task's `harness`: a
                // node that doesn't keep it can have started the run again
                // on another harness, so its row leaves the harness unknown
                // (NULL — store/owned.rs then lets the run go on until it is
                // closed), never the one kept here before.
                const UNKNOWN_WHEN_UNSENT: &[(&str, &str)] = &[("agent_tasks", "harness")];
                // A COUNT THAT ONLY GROWS — a task's writes held for the
                // owner (v81) — is merged from both copies, whichever row
                // wins: the greater count stays. Taken with the newer row, a
                // stop or cancel made elsewhere before the count reached it
                // would put the count back (the `merge_for_good` rule).
                const GROWS_ONLY: &[(&str, &str)] = &[("agent_tasks", "held_writes")];
                // A TASK'S CHECKS ARE FROZEN WHEN IT IS MADE (v82, store
                // checks.rs): the first a node holds stays, whatever a newer
                // row says; their ANSWERS only fill in, merged from both
                // copies below whichever row wins (`merge_results`).
                const FROZEN: &[(&str, &str)] =
                    &[("agent_tasks", "recipe"), ("agent_tasks", "checks")];
                const MERGED: &[(&str, &str)] = &[("agent_tasks", "check_results")];
                let cols: Vec<&str> = cols
                    .iter()
                    .copied()
                    .filter(|c| {
                        row.get(*c).is_some() || UNKNOWN_WHEN_UNSENT.contains(&(*table, *c))
                    })
                    .collect();
                let values: Vec<rusqlite::types::Value> = cols
                    .iter()
                    .map(|c| match row.get(*c) {
                        Some(Value::String(s)) => rusqlite::types::Value::Text(s.clone()),
                        Some(Value::Number(n)) => {
                            rusqlite::types::Value::Integer(n.as_i64().unwrap_or(0))
                        }
                        Some(Value::Bool(b)) => rusqlite::types::Value::Integer(*b as i64),
                        _ => rusqlite::types::Value::Null,
                    })
                    .collect();
                let placeholders = (1..=cols.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                // a count that only grows is merged from both copies below,
                // never taken with the newer row (`GROWS_ONLY`)
                let updates = cols
                    .iter()
                    .filter(|c| {
                        **c != key_col
                            && !GROWS_ONLY.contains(&(*table, **c))
                            && !MERGED.contains(&(*table, **c))
                    })
                    .map(|c| {
                        if FROZEN.contains(&(*table, *c)) {
                            format!("{c} = COALESCE({table}.{c}, excluded.{c})")
                        } else {
                            format!("{c} = excluded.{c}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                // the directory settles a tie too (stamps have whole
                // seconds: a node leaving an agent and the node taking it
                // can write in the same one): a live entry over a removed
                // one, then the greater node id — every node keeps the same
                let tie = if *table == "agent_directory" {
                    " OR (excluded.updated_at = agent_directory.updated_at
                          AND (excluded.removed < agent_directory.removed
                               OR (excluded.removed = agent_directory.removed
                                   AND excluded.node_id > agent_directory.node_id)))"
                } else {
                    ""
                };
                // AN ENDED TASK STAYS ENDED (`TASK_ENDED`): a copy from a
                // node that hasn't seen the end yet — the host still
                // counting a run's tool calls in a later second than a
                // cancel made here — never takes it back to proposed,
                // queued or running, however new its stamp. No node reopens
                // an ended task (`move_agent_task`), so only a stale copy
                // can try. The end it sends is taken below.
                let ended = ended_sql();
                let stays_ended = if *table == "agent_tasks" {
                    format!(
                        " AND NOT (agent_tasks.status IN {ended}
                                   AND COALESCE(excluded.status, '') NOT IN {ended})"
                    )
                } else {
                    String::new()
                };
                applied += tx.execute(
                    &format!(
                        "INSERT INTO {table} ({}) VALUES ({placeholders})
                         ON CONFLICT({key_col}) DO UPDATE SET {updates}
                         WHERE (excluded.updated_at > {table}.updated_at{tie}){stays_ended}",
                        cols.join(",")
                    ),
                    rusqlite::params_from_iter(values.iter()),
                )?;
                // ...and a task still open here takes the end a peer sends
                // however old its stamp: a cancel made elsewhere before the
                // host's last count of a run (or a run ended there before a
                // later write here) is a change of state HERE, stamped past
                // the row's own (`task_stamp_sql`). Only the end is taken
                // (status, and the result, error, end time and output labels
                // it came with); what this node counted stays, and the newer
                // stamp carries
                // it back to the node that ended the task, which takes it
                // (two ends: the newer wins, as before) — so both settle on
                // one row. Kept at the sender's older stamp, the two copies
                // would differ for good.
                if *table == "agent_tasks" {
                    let text = |c: &str| row.get(c).and_then(|v| v.as_str());
                    if let (Some(id), Some(status)) = (text("id"), text("status")) {
                        if TASK_ENDED.contains(&status) {
                            let mut sets = vec!["status = ?2".to_string()];
                            let mut args: Vec<rusqlite::types::Value> = vec![
                                id.to_string().into(),
                                status.to_string().into(),
                                now_utc().into(),
                            ];
                            // what the end brings: the run's outcome and the
                            // labels of what it brought back (a fetch's output
                            // is handed on only with them); a value it doesn't
                            // carry — a cancel's empty result — never wipes
                            // the one held here, as `move_agent_task` keeps it
                            for column in ["result", "error", "finished_at", "output_labels"] {
                                if let Some(Value::String(s)) = row.get(column) {
                                    args.push(rusqlite::types::Value::Text(s.clone()));
                                    sets.push(format!(
                                        "{column} = COALESCE(?{}, {column})",
                                        args.len()
                                    ));
                                }
                            }
                            applied += tx.execute(
                                &format!(
                                    "UPDATE agent_tasks SET {}, updated_at = {}
                                     WHERE id = ?1 AND status NOT IN {ended}",
                                    sets.join(", "),
                                    task_stamp_sql(3)
                                ),
                                rusqlite::params_from_iter(args.iter()),
                            )?;
                        }
                    }
                }
                for (_, column) in MERGED.iter().filter(|(t, _)| t == table) {
                    if let (Some(id), Some(Value::String(theirs))) =
                        (row.get(key_col).and_then(|v| v.as_str()), row.get(*column))
                    {
                        let theirs: Vec<super::CheckResult> =
                            serde_json::from_str(theirs).unwrap_or_default();
                        let held: Option<String> = tx
                            .query_row(
                                &format!("SELECT {column} FROM {table} WHERE {key_col} = ?1"),
                                rusqlite::params![id],
                                |r| r.get(0),
                            )
                            .optional()?
                            .flatten();
                        let mine: Vec<super::CheckResult> = held
                            .as_deref()
                            .and_then(|h| serde_json::from_str(h).ok())
                            .unwrap_or_default();
                        let merged = super::merge_results(&mine, &theirs);
                        if merged != mine {
                            tx.execute(
                                &format!("UPDATE {table} SET {column} = ?2 WHERE {key_col} = ?1"),
                                rusqlite::params![id, serde_json::to_string(&merged)?],
                            )?;
                        }
                    }
                }
                // ...and checks a task holds none of here are filled in from
                // the peer's copy whatever its stamp: they are set once, just
                // after the task is made, and a copy taken before then (or a
                // newer row here that never had them) would keep none for
                // good — the FROZEN rule keeps the first a node holds
                if *table == "agent_tasks" {
                    let text = |c: &str| row.get(c).and_then(|v| v.as_str());
                    if let (Some(id), true) = (
                        text("id"),
                        text("recipe").is_some() || text("checks").is_some(),
                    ) {
                        applied += tx.execute(
                            "UPDATE agent_tasks SET recipe = ?2, checks = ?3
                             WHERE id = ?1 AND recipe IS NULL AND checks IS NULL",
                            rusqlite::params![id, text("recipe"), text("checks")],
                        )?;
                    }
                }
                for (_, column) in GROWS_ONLY.iter().filter(|(t, _)| t == table) {
                    if let (Some(id), Some(count)) = (
                        row.get(key_col).and_then(|v| v.as_str()),
                        row.get(*column).and_then(|v| v.as_i64()),
                    ) {
                        applied += tx.execute(
                            &format!(
                                "UPDATE {table} SET {column} = ?2 WHERE {key_col} = ?1 AND {column} < ?2"
                            ),
                            rusqlite::params![id, count],
                        )?;
                    }
                }
                // an agent's clearance and charter: each last-writer-wins
                // by ITS stamp, so a policy edit made elsewhere (a newer
                // `updated_at` over a row that never held the newer one)
                // can't wipe it, and neither change can undo a newer policy
                // or the other. A sender that sends no stamp (a node from
                // before it had one) leaves it as it is, and only an agent's
                // row holds either (`agent_id_shaped`, the one rule).
                if *table == "governance" {
                    let id = row
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|id| super::clearance::agent_id_shaped(id));
                    let text = |c: &str| row.get(c).and_then(|v| v.as_str());
                    if let (Some(id), Some(raw), Some(at)) =
                        (id, text("clearance"), text("clearance_at"))
                    {
                        applied += super::clearance::clearance_lww(&tx, id, raw, at)?;
                    }
                    if let (Some(id), Some(raw), Some(at)) =
                        (id, text("charter"), text("charter_at"))
                    {
                        applied += super::charters::charter_lww(&tx, id, raw, at)?;
                    }
                    // the stop (v80): by its own stamp too. A sender that
                    // sends none — a node from before the stop — leaves it
                    // as it is: its row never starts a stopped agent again.
                    if let (Some(id), Some(raw), Some(at)) = (id, text("stop"), text("stop_at")) {
                        applied += super::supervision::stop_lww(&tx, id, raw, at)?;
                    }
                    // what it can see (v87): the same — an older node's row
                    // never opens or closes a kind
                    if let (Some(id), Some(raw), Some(at)) = (id, text("sees"), text("sees_at")) {
                        applied += super::sees::sees_lww(&tx, id, raw, at)?;
                    }
                    // how it communicates (v88): the same
                    if let (Some(id), Some(raw), Some(at)) = (id, text("comms"), text("comms_at")) {
                        applied += super::agent_log::comms_lww(&tx, id, raw, at)?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(applied)
    }
}

/// What `Store::start_agent_task` did.
#[derive(Debug)]
pub enum TaskStart {
    /// It runs now (the task as it is).
    Started(Box<AgentTaskRow>),
    /// It wasn't queued (started already, ended, or gone): nothing done.
    NotQueued,
    /// A run of a standing order that runs on another node (its host, or
    /// the node the directory names), or a task whose agent the directory
    /// says lives elsewhere or is leaving: nothing done here.
    NotHere,
    /// A run of a standing order that may not start: cancelled, and why.
    Cancelled(&'static str),
}

/// This node's directory entry for an agent (`publish_agent`).
fn publish_on(
    conn: &rusqlite::Connection,
    agent: &AgentRow,
    node_id: &str,
    node_name: &str,
    removed: bool,
) -> Result<()> {
    conn.execute(
        "INSERT INTO agent_directory (agent_id, node_id, node_name, name, harness, enabled, removed, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(agent_id) DO UPDATE SET node_id = excluded.node_id, node_name = excluded.node_name,
             name = excluded.name, harness = excluded.harness, enabled = excluded.enabled,
             removed = excluded.removed, updated_at = excluded.updated_at",
        rusqlite::params![agent.id, node_id, node_name, agent.name, agent.harness,
            agent.enabled as i64, removed as i64, now_utc()],
    )?;
    Ok(())
}

/// A TASK'S STAMP ONLY MOVES FORWARD: the SQL a write to an `agent_tasks`
/// row sets `updated_at` to — `?{now}` (this node's clock), or a second past
/// the row's own stamp when that isn't earlier (`repair::stamp_after`, in
/// SQL; one that can't be read gives way to now). The agents leg takes a
/// row only when strictly newer, and stamps have whole seconds: writes made
/// one after another — a fetch's output labels then its `done`, a chained
/// task made, given its chain, then set waiting — would otherwise tie, and
/// a write after one stamped ahead of the clock would go back, so a peer
/// that read the row between them would keep the earlier state for good.
/// Every write that changes a task's STATE stamps it this way — its status
/// (a cancel, a start, an end), its chain and its claim, its output labels,
/// its brief; the counts and notes a run's tool calls add use
/// `task_touch_sql`.
pub(super) fn task_stamp_sql(now: usize) -> String {
    format!(
        "CASE WHEN ?{now} > updated_at THEN ?{now}
              ELSE COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', updated_at, '+1 second'), ?{now})
         END"
    )
}

/// A COUNT OR A NOTE A RUN'S TOOL CALLS ADD — an action counted, an input
/// or output noted, a taint or a label, a held write — stamps the row the
/// later of `?{now}` and its own stamp: never back, and never further
/// ahead of the clock. A busy run makes several such writes a second, and each a second
/// past the last would carry the row minutes ahead of every clock, so a
/// cancel made on another node later would lose to it (the agents leg
/// takes only a newer row). One that ties with what a peer read reaches it
/// with the next write in a later second, or with the task's next state
/// change (`task_stamp_sql`, past it) — but once the task has ENDED
/// nothing comes after it, so then it stamps past its own as a state change
/// does. A stamp that can't be read gives way to now.
pub(super) fn task_touch_sql(now: usize) -> String {
    format!(
        "CASE WHEN ?{now} > updated_at THEN ?{now}
              WHEN status IN ('done','failed','cancelled','refused')
                  THEN COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', updated_at, '+1 second'), ?{now})
              ELSE COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', updated_at), ?{now})
         END"
    )
}

/// The clearance a run starting now starts under, as this node holds it
/// (`clearance_identity`: its stamp and its value): its reports count in
/// the agent's compartments only while that is the clearance it holds.
fn clearance_under(conn: &rusqlite::Connection, agent: Option<&str>) -> Result<Option<String>> {
    let Some(agent) = agent else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT clearance, clearance_at FROM governance WHERE id = ?1",
            [agent],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .optional()?
        .and_then(|(raw, at)| Some(super::clearance::clearance_identity(&raw?, &at?)))
        .filter(|identity| !identity.is_empty()))
}

/// The most taint labels kept on one task.
pub const MAX_TAINT_LABELS: usize = 100;

pub(super) fn capped_labels(labels: &[ContentLabel]) -> Vec<ContentLabel> {
    let mut out: Vec<ContentLabel> = Vec::new();
    for label in labels {
        if out.len() >= MAX_TAINT_LABELS {
            break;
        }
        if !out.contains(label) {
            out.push(label.clone());
        }
    }
    out
}

/// The most labels Ask's own brief may rest on. A brief is checked again
/// at dispatch from its labels, so every one of them is kept: an ask that
/// read more than this hands on a cut-back brief instead
/// (daemon agents/clearance.rs `brief_for`).
pub const MAX_BRIEF_LABELS: usize = 400;

/// The labels kept with a brief, once each. Every label but the owner's
/// own words is kept, however many: a dependency left out would not be
/// read again at dispatch, and a memory moved into the vault while the
/// task waited would still go out. The owner's words never change and
/// always pass, so only they stop at the cap.
pub(super) fn brief_labels_kept(labels: &[ContentLabel]) -> Vec<ContentLabel> {
    let mut out: Vec<ContentLabel> = Vec::new();
    for label in labels {
        if out.contains(label) {
            continue;
        }
        if label.kind == super::clearance::OWNER_WORDS && out.len() >= MAX_BRIEF_LABELS {
            continue;
        }
        out.push(label.clone());
    }
    out
}

/// The most of an approval's detail kept, in characters. An action's whole
/// input is kept up to here, so its card can show all of it (0.5.100: it
/// used to be cut at 8000 characters, which broke the JSON and lost the
/// input and the reason both). Past it the input is clipped, and
/// `input_chars` says how long it was, so the card can say so.
const DETAIL_CHARS: usize = 100_000;

fn fit_detail(detail: &Value) -> String {
    let text = detail.to_string();
    if text.chars().count() <= DETAIL_CHARS {
        return text;
    }
    let Some(input) = detail.get("input") else {
        return json!({"tool": detail.get("tool"), "reason": detail.get("reason"),
            "input_chars": text.chars().count()})
        .to_string();
    };
    let input_chars = input.to_string().chars().count();
    let mut fitted = detail.clone();
    fitted["input_chars"] = json!(input_chars);
    // every field kept, each long one cut in its middle: a command after
    // a long file body still shows, and so does the end of a long command
    for max in [FIELD_CHARS, FIELD_CHARS / 10] {
        fitted["input"] = clip_fields(input, max);
        let text = fitted.to_string();
        if text.chars().count() <= DETAIL_CHARS {
            return text;
        }
    }
    json!({
        "tool": detail.get("tool"),
        "reason": detail.get("reason"),
        "input": "(too long to keep)",
        "input_chars": input_chars,
    })
    .to_string()
}

/// The most of one input field kept when an input is too long.
const FIELD_CHARS: usize = 20_000;

/// Every string in `value` longer than `max` cut to its first and last
/// `max / 2` characters, the cut said in the middle.
fn clip_fields(value: &Value, max: usize) -> Value {
    match value {
        Value::String(s) => {
            let n = s.chars().count();
            if n <= max {
                return value.clone();
            }
            let head: String = s.chars().take(max / 2).collect();
            let tail: String = s.chars().skip(n - max / 2).collect();
            json!(format!(
                "{head}\n⟪… {} characters not kept …⟫\n{tail}",
                n - max
            ))
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| clip_fields(v, max)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), clip_fields(v, max)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A decided approval's detail, for the history: its input kept short.
fn history_detail(mut detail: Value) -> Value {
    if let Some(input) = detail.get("input") {
        if input.to_string().chars().count() > 2000 {
            let clipped = clip_fields(input, 1000);
            if detail.get("input_chars").is_none() {
                detail["input_chars"] = json!(input.to_string().chars().count());
            }
            detail["input"] = clipped;
        }
    }
    detail
}

/// An action's input as its card shows it: one entry per field, strings
/// as they are (a command keeps its lines), anything else as indented
/// JSON — and every unseen character revealed.
fn shown_input(detail: &Value) -> Option<Value> {
    let field = |name: &str, value: &Value| {
        let text = match value {
            Value::String(s) => s.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };
        json!({"field": unseen::reveal(name), "text": unseen::reveal(&text)})
    };
    Some(match detail.get("input")? {
        Value::Object(map) => Value::Array(map.iter().map(|(k, v)| field(k, v)).collect()),
        other => json!([field("", other)]),
    })
}

/// An approval's columns as `row_to_approval` reads them (`a` the approval,
/// `t` its task).
fn approval_cols() -> String {
    format!(
        "a.id, a.task_id, a.kind, a.class, a.summary, a.detail, a.status, a.decided_by,
         a.decided_at, a.created_at, t.request, t.sensitive, t.agent_id, t.brief, {}",
        put_away_sql("t.brief_labels")
    )
}

/// The pending approvals of every agent, its newest `?1` (ordered by
/// agent, then newest first), each with `total`, how many its agent has —
/// `seen` the caller's filter on `t` (a vault-open ask's tasks). ONE walk
/// of the pending approvals (`idx_agent_approvals_status`, each task by its
/// key), ranked by their ids alone — never their detail, which can be long
/// — in one sort (both numbers over one window), then each listed one read
/// whole by its key.
/// Which pending approvals a viewer may see: those of a task born of a
/// vault-open ask only with `include_sensitive` (the viewer's vault open).
/// THE ONE RULE for every read of what waits for the owner — the digest's
/// page, the roster's cards and Ask's counts. A bool, never the caller's
/// text, goes into the statement.
fn pending_seen(include_sensitive: bool) -> &'static str {
    if include_sensitive {
        ""
    } else {
        " AND COALESCE(t.sensitive, 0) = 0"
    }
}

/// One agent's pending approvals the viewer may see (`seen`), counted:
/// (tasks to start, all of them).
pub(crate) fn pending_counts_of_agent_sql(seen: &str) -> String {
    format!(
        "SELECT COALESCE(SUM(a.kind = 'dispatch'), 0), COUNT(*)
         FROM agent_tasks t JOIN agent_approvals a ON a.task_id = t.id
         WHERE t.agent_id = ?1 AND a.status = 'pending'{seen}"
    )
}

pub(crate) fn approvals_by_agent_sql(seen: &str) -> String {
    format!(
        "SELECT {}, ranked.total AS total
         FROM (SELECT a.id AS id,
                      ROW_NUMBER() OVER w AS n,
                      COUNT(*) OVER (w ROWS BETWEEN UNBOUNDED PRECEDING
                                       AND UNBOUNDED FOLLOWING) AS total
                 FROM agent_approvals a JOIN agent_tasks t ON t.id = a.task_id
                WHERE a.status = 'pending'{seen}
               WINDOW w AS (PARTITION BY t.agent_id ORDER BY a.created_at DESC)) ranked
         JOIN agent_approvals a ON a.id = ranked.id
         LEFT JOIN agent_tasks t ON t.id = a.task_id
         WHERE ranked.n <= ?1
         ORDER BY t.agent_id, a.created_at DESC",
        approval_cols()
    )
}

/// An approval as its card shows it (`approval_cols`, in that order), for a
/// viewer whose vault is open: `close_brief` comes before any other sees it.
fn row_to_approval(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let detail = row
        .get::<_, Option<String>>(5)?
        .and_then(|d| serde_json::from_str::<Value>(&d).ok());
    let request = row.get::<_, Option<String>>(10)?;
    let brief = row.get::<_, Option<String>>(13)?;
    let kind = row.get::<_, String>(2)?;
    let status = row.get::<_, String>(6)?;
    // What the owner reads before deciding (a PENDING approval's card): the
    // whole input, and for a dispatch the task and what the agent will be
    // told — every character they couldn't see shown as a mark (unseen.rs),
    // and counted only where shown. A decided one is history: its input
    // stays short.
    let pending = status == "pending";
    let dispatch = kind == "dispatch";
    let hidden = if pending {
        detail.as_ref().map_or(0, |d| hidden_in(&d["input"]))
            + if dispatch {
                request.as_deref().map_or(0, unseen::count)
                    + brief.as_deref().map_or(0, unseen::count)
            } else {
                0
            }
    } else {
        0
    };
    let input_shown = detail.as_ref().filter(|_| pending).and_then(shown_input);
    let detail = detail.map(|d| if pending { d } else { history_detail(d) });
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "task_id": row.get::<_, String>(1)?,
        "kind": kind,
        "class": row.get::<_, Option<String>>(3)?,
        "summary": unseen::reveal(&row.get::<_, String>(4)?),
        "input_shown": input_shown,
        "input_clipped": detail.as_ref().and_then(|d| d["input_chars"].as_u64()),
        "hidden": hidden,
        "detail": detail,
        "status": status,
        "decided_by": row.get::<_, Option<String>>(7)?,
        "decided_at": row.get::<_, Option<String>>(8)?,
        "created_at": row.get::<_, String>(9)?,
        "request": request.as_deref().map(unseen::reveal),
        "brief": brief.as_deref().map(unseen::reveal),
        // (so far) that a note given with the task is put away by now
        "brief_closed": row.get::<_, i64>(14)? != 0,
        "sensitive": row.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
        "agent_id": row.get::<_, Option<String>>(12)?,
    }))
}

/// Unseen characters anywhere in a JSON value's strings.
fn hidden_in(value: &Value) -> usize {
    match value {
        Value::String(s) => unseen::count(s),
        Value::Array(items) => items.iter().map(hidden_in).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| unseen::count(k) + hidden_in(v))
            .sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }
    fn actor() -> Actor {
        Actor::new("human:test")
    }

    /// A NOTE ON A RUNNING TASK CHANGES NOTHING ELSE: the harness its run
    /// started on stays with it, and one that ended, or waits, gets none and
    /// stays as it is.
    #[test]
    fn test_a_note_on_a_running_task_changes_nothing_else() {
        let s = store();
        let t = s
            .create_agent_task(&actor(), None, Some("ag_a"), "r", "b", &[], None, false)
            .unwrap();
        let now = || s.agent_task(&t.id).unwrap().unwrap();
        let note = || s.note_running_agent_task(&actor(), &t.id, "no answer yet");
        assert!(!note().unwrap(), "{}", now().status);
        assert_eq!(now().error.unwrap_or_default(), "");

        s.start_agent_task_run(&actor(), &t.id, "antigravity", None, None)
            .unwrap();
        assert!(note().unwrap());
        assert_eq!(now().status, "running");
        assert_eq!(now().error.as_deref(), Some("no answer yet"));
        let on = s.agent_task_harness(&t.id).unwrap();
        assert_eq!(on.as_deref(), Some("antigravity"));
        s.clear_agent_task_note(&actor(), &t.id, "no answer yet")
            .unwrap();
        assert_eq!(now().error.as_deref(), Some(""));

        s.set_agent_task_status(&actor(), &t.id, "cancelled", None, None, None)
            .unwrap();
        assert!(!note().unwrap());
        assert_eq!(now().status, "cancelled");
        assert_eq!(now().error.as_deref(), Some(""));
        let again = s.set_agent_task_status(&actor(), &t.id, "running", None, None, None);
        assert!(again.unwrap_err().to_string().contains("already ended"));
        assert!(!s.note_running_agent_task(&actor(), "at_none", "x").unwrap());
    }

    /// A CHAINED TASK IS CLAIMED ONCE: a second claim while the first holds
    /// is refused; once it is decided (an approval) none is taken; a claim
    /// a pass left part way is taken again only once it is stale; and a
    /// task that isn't waiting — queued, or not chained — is never claimed.
    #[test]
    fn test_a_chained_task_is_claimed_once_until_its_claim_goes_stale() {
        let s = store();
        let made = |chained: bool| {
            let t = s
                .create_agent_task(
                    &actor(),
                    None,
                    Some("ag_doer"),
                    "use it",
                    "use it",
                    &[],
                    None,
                    false,
                )
                .unwrap();
            if chained {
                s.set_agent_task_chain(&actor(), &t.id, None, Some("at_fetch"))
                    .unwrap();
            }
            t.id
        };
        let id = made(true);
        assert!(s.claim_chained_task(&actor(), &id).unwrap());
        assert_eq!(
            s.agent_task(&id).unwrap().unwrap().error.as_deref(),
            Some(CHAIN_CLAIMED)
        );
        assert!(!s.claim_chained_task(&actor(), &id).unwrap(), "held");
        // the pass that held it stopped part way: stale, it is claimed again
        s.lock()
            .execute(
                "UPDATE agent_tasks SET updated_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
                [&id],
            )
            .unwrap();
        assert!(s.claim_chained_task(&actor(), &id).unwrap(), "stale");
        // decided: never claimed again, the claim's note cleared
        s.add_approval(
            &id,
            "dispatch",
            None,
            "Doer → use it",
            &json!({}),
            "pending",
            None,
        )
        .unwrap();
        s.clear_agent_task_note(&actor(), &id, CHAIN_CLAIMED)
            .unwrap();
        assert_eq!(
            s.agent_task(&id).unwrap().unwrap().error.as_deref(),
            Some("")
        );
        assert!(!s.claim_chained_task(&actor(), &id).unwrap(), "decided");
        // another note stays
        let refused = made(true);
        s.set_agent_task_status(
            &actor(),
            &refused,
            "refused",
            None,
            Some("not allowed"),
            None,
        )
        .unwrap();
        s.clear_agent_task_note(&actor(), &refused, CHAIN_CLAIMED)
            .unwrap();
        assert_eq!(
            s.agent_task(&refused).unwrap().unwrap().error.as_deref(),
            Some("not allowed")
        );
        assert!(!s.claim_chained_task(&actor(), &refused).unwrap(), "ended");
        // queued, or not chained: not waiting
        let queued = made(true);
        s.set_agent_task_status(&actor(), &queued, "queued", None, None, None)
            .unwrap();
        assert!(!s.claim_chained_task(&actor(), &queued).unwrap());
        assert!(!s.claim_chained_task(&actor(), &made(false)).unwrap());
    }

    /// The request path's key lookup searches an index, never the table.
    #[test]
    fn test_the_key_lookup_searches_an_index() {
        let s = store();
        let conn = s.lock();
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {AGENT_HOLDING_KEY_SQL}"))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map(["key"], |r| r.get(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("USING INDEX idx_agents_key_id")),
            "{plan:?}"
        );
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN")),
            "{plan:?}"
        );
    }

    #[test]
    fn test_default_is_ask_first_and_presets_widen_only_what_they_name() {
        let p = Policy::default();
        for class in ACTION_CLASSES {
            assert!(
                matches!(decide(&p, class, None), Decision::Ask(_)),
                "{class}"
            );
        }
        let assistant = Policy::preset("assistant").unwrap();
        assert_eq!(decide(&assistant, "read", None), Decision::Auto);
        assert!(matches!(
            decide(&assistant, "communicate", None),
            Decision::Ask(_)
        ));
        assert!(matches!(
            decide(&assistant, "spend", None),
            Decision::Ask(_)
        ));
        let delegate = Policy::preset("delegate").unwrap();
        assert_eq!(decide(&delegate, "communicate", None), Decision::Auto);
        assert!(
            matches!(decide(&delegate, "spend", None), Decision::Ask(_)),
            "money always asks in presets"
        );
        assert!(matches!(decide(&delegate, "files", None), Decision::Ask(_)));
        assert!(Policy::preset("reckless").is_none());
        // unknown classes are `other`, which asks
        assert!(matches!(
            decide(&delegate, "launch_missiles", None),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn test_taint_rule_and_never() {
        let mut p = Policy::preset("delegate").unwrap();
        let why = Some("imported content (ep_1)");
        // after untrusted reads, data-carrying actions need a human…
        assert!(
            matches!(decide(&p, "communicate", why), Decision::Ask(r) if r.contains("read imported"))
        );
        assert!(matches!(decide(&p, "web", why), Decision::Ask(_)));
        // …and so do calendar invites, record writes and plain reads
        assert!(matches!(decide(&p, "schedule", why), Decision::Ask(_)));
        assert!(matches!(decide(&p, "write_record", why), Decision::Ask(_)));
        assert!(matches!(decide(&p, "read", why), Decision::Ask(r) if r.contains("reads next")));
        // untainted, the preset's automatic classes stay automatic
        assert_eq!(decide(&p, "read", None), Decision::Auto);
        assert_eq!(decide(&p, "schedule", None), Decision::Auto);
        // the guard can be switched off (decision C)
        p.taint_guard = false;
        assert_eq!(decide(&p, "communicate", why), Decision::Auto);
        assert_eq!(decide(&p, "read", why), Decision::Auto);
        // never wins over everything
        p.modes.insert("spend".into(), "never".into());
        assert!(matches!(decide(&p, "spend", None), Decision::Never(_)));
        let classes = vec!["read".to_string(), "spend".to_string()];
        assert!(matches!(decide_all(&p, &classes, None), Decision::Never(_)));
        let mixed = vec!["read".to_string(), "files".to_string()];
        assert!(matches!(decide_all(&p, &mixed, None), Decision::Ask(_)));
    }

    #[test]
    fn test_a_tainted_task_never_runs_on_its_own() {
        let why = Some("imported content (ep_1)");
        let everything_auto = Policy {
            modes: ACTION_CLASSES
                .iter()
                .map(|c| (c.to_string(), "auto".to_string()))
                .collect(),
            ..Policy::default()
        };
        let mut policies: Vec<Policy> = PRESETS
            .iter()
            .map(|(n, _)| Policy::preset(n).unwrap())
            .collect();
        policies.push(everything_auto.clone());
        // Whatever the preset, class or model-chosen class name (unknown
        // ones are `other`), a tainted action asks first…
        for p in &policies {
            for class in ACTION_CLASSES.iter().chain(&["launch_missiles", ""]) {
                assert!(
                    matches!(decide(p, class, why), Decision::Ask(_)),
                    "{class} under {:?}",
                    p.modes
                );
            }
            for needs in [
                vec![],
                vec!["read".to_string()],
                vec!["read".into(), "write_record".into()],
            ] {
                assert!(
                    matches!(decide_all(p, &needs, why), Decision::Ask(_)),
                    "{needs:?}"
                );
            }
        }
        // …except that never stays never.
        let mut p = everything_auto;
        p.modes.insert("spend".into(), "never".into());
        assert!(matches!(decide(&p, "spend", why), Decision::Never(_)));
        assert!(matches!(
            decide_all(&p, &["read".into(), "spend".into()], why),
            Decision::Never(_)
        ));
        // Only `read` is outside the data-carrying list.
        let mut sensitive: Vec<&str> = TAINT_SENSITIVE.to_vec();
        sensitive.push("read");
        sensitive.sort_unstable();
        let mut all = ACTION_CLASSES.to_vec();
        all.sort_unstable();
        assert_eq!(sensitive, all);
    }

    #[test]
    fn test_a_task_that_names_no_class_is_other() {
        let p = Policy::preset("delegate").unwrap();
        assert!(matches!(decide_all(&p, &[], None), Decision::Ask(r) if r.contains("\"other\"")));
        let mut open = p.clone();
        open.modes.insert("other".into(), "never".into());
        assert!(matches!(decide_all(&open, &[], None), Decision::Never(_)));
    }

    #[test]
    fn test_policy_storage_global_and_agent_overrides() {
        let s = store();
        assert_eq!(s.global_policy().unwrap(), Policy::default());
        let stored = s
            .set_policy(
                &actor(),
                "global",
                &json!({
                    "modes": {"read": "auto", "spend": "sometimes", "bogus": "auto"},
                    "taint_guard": true, "tasks_per_day": 999_999
                }),
            )
            .unwrap();
        assert_eq!(stored["modes"]["read"], "auto");
        assert_eq!(
            stored["modes"]["spend"], "ask",
            "an unknown mode is ignored"
        );
        assert!(stored["modes"].get("bogus").is_none());
        assert_eq!(stored["tasks_per_day"], 1000, "limits are clamped");

        let agent = s
            .save_agent(
                &actor(),
                None,
                &AgentIn {
                    name: "Code".into(),
                    harness: "claude_code".into(),
                    config: json!({"workdir": "/tmp/x", "api_key": "LEAK"}),
                    enabled: None,
                },
            )
            .unwrap();
        assert!(
            agent.config.get("api_key").is_none(),
            "secrets never land in config"
        );
        assert!(s.set_policy(&actor(), "ag_nope", &json!({})).is_err());
        s.set_policy(
            &actor(),
            &agent.id,
            &json!({"modes": {"communicate": "never"}}),
        )
        .unwrap();
        let eff = s.effective_policy(Some(&agent.id)).unwrap();
        assert_eq!(eff.mode("read"), "auto", "inherits the global setting");
        assert_eq!(eff.mode("communicate"), "never", "its own override wins");
        assert_eq!(s.effective_policy(None).unwrap().mode("communicate"), "ask");
        assert!(s
            .save_agent(
                &actor(),
                None,
                &AgentIn {
                    name: "x".into(),
                    harness: "skynet".into(),
                    config: json!({}),
                    enabled: None,
                }
            )
            .is_err());
        s.delete_agent(&actor(), &agent.id).unwrap();
        assert!(s.agent(&agent.id).unwrap().is_none());
        assert_eq!(s.agent_policy_overrides(&agent.id).unwrap(), json!({}));
    }

    #[test]
    fn test_task_lifecycle_and_approvals() {
        let s = store();
        let task = s
            .create_agent_task(
                &actor(),
                Some("ask_1"),
                None,
                "email the plumber",
                "Send…",
                &["communicate".into(), "warp".into(), "communicate".into()],
                None,
                false,
            )
            .unwrap();
        assert_eq!(task.status, "proposed");
        assert_eq!(task.classes, vec!["communicate", "other"]);
        let ap = s
            .add_approval(
                &task.id,
                "dispatch",
                None,
                "send an email",
                &json!({}),
                "pending",
                None,
            )
            .unwrap();
        assert_eq!(s.pending_approvals(false).unwrap().len(), 1);
        let decided = s.decide_approval(&ap, true, "human:dashboard").unwrap();
        assert_eq!(decided["status"], "approved");
        assert!(
            s.decide_approval(&ap, false, "human:dashboard").is_err(),
            "decided once"
        );
        s.set_agent_task_status(&actor(), &task.id, "queued", None, None, None)
            .unwrap();
        s.set_agent_task_status(&actor(), &task.id, "running", None, None, None)
            .unwrap();
        assert_eq!(s.agent_tasks_started_today().unwrap(), 1);
        assert_eq!(s.bump_agent_task_actions(&task.id).unwrap(), 1);
        let done = s
            .set_agent_task_status(&actor(), &task.id, "done", Some("sent"), None, None)
            .unwrap();
        assert_eq!(done.result.as_deref(), Some("sent"));
        assert!(
            s.set_agent_task_status(&actor(), &task.id, "running", None, None, None)
                .is_err(),
            "ended stays ended"
        );

        // a sensitive task hides from a locked view, approvals included
        let secret = s
            .create_agent_task(&actor(), None, None, "x", "y", &[], None, true)
            .unwrap();
        s.add_approval(
            &secret.id,
            "dispatch",
            None,
            "z",
            &json!({}),
            "pending",
            None,
        )
        .unwrap();
        assert_eq!(s.agent_tasks(10, false).unwrap().len(), 1);
        assert_eq!(s.agent_tasks(10, true).unwrap().len(), 2);
        assert!(s.pending_approvals(false).unwrap().is_empty());
        assert_eq!(s.pending_approvals(true).unwrap().len(), 1);
    }

    #[test]
    fn test_pending_approval_pages_filter_private_before_the_limit() {
        let s = store();
        for (id, sensitive) in [("a", false), ("b", true), ("c", false), ("d", true)] {
            let task = s
                .create_agent_task(&actor(), None, None, id, id, &[], None, sensitive)
                .unwrap();
            let approval = s
                .add_approval(&task.id, "dispatch", None, id, &json!({}), "pending", None)
                .unwrap();
            s.lock()
                .execute(
                    "UPDATE agent_approvals SET created_at = ?2 WHERE id = ?1",
                    rusqlite::params![approval, id],
                )
                .unwrap();
        }
        let (first, total) = s.pending_approvals_window(false, 1, 0).unwrap();
        assert_eq!(total, 2);
        assert_eq!(first[0]["summary"], "c");
        let (second, _) = s.pending_approvals_window(false, 1, 1).unwrap();
        assert_eq!(second[0]["summary"], "a");
        assert!(s
            .pending_approvals_window(false, 1, 2)
            .unwrap()
            .0
            .is_empty());
        assert_eq!(s.pending_approvals_window(true, 1, 0).unwrap().1, 4);
    }

    #[test]
    fn test_an_approval_card_shows_the_whole_input_and_what_hides_in_it() {
        let s = store();
        let task = s
            .create_agent_task(
                &actor(),
                None,
                None,
                "tidy up\u{200B}",
                "Clean the folder\u{E0041}",
                &[],
                None,
                false,
            )
            .unwrap();
        // a long command: the dangerous part sits past the first 300
        // characters, and the whole detail is past the old 8000 cut
        let command = format!("echo {} && rm -rf ~/x\u{202E}", "a".repeat(9000));
        s.add_approval(
            &task.id,
            "tool",
            Some("files"),
            "Bash: echo aaaa…",
            &json!({"tool": "Bash", "input": {"command": command, "description": "list"}, "reason": "ask first"}),
            "pending",
            None,
        )
        .unwrap();
        let card = &s.pending_approvals(false).unwrap()[0];
        assert_eq!(
            card["detail"]["reason"], "ask first",
            "the detail still parses"
        );
        let fields = card["input_shown"].as_array().unwrap();
        let shown = fields.iter().find(|f| f["field"] == "command").unwrap()["text"]
            .as_str()
            .unwrap();
        assert!(
            shown.ends_with("rm -rf ~/x⟦U+202E⟧"),
            "the whole command, revealed"
        );
        assert_eq!(card["hidden"], 1, "counted where it's shown: the input");
        assert!(card["input_clipped"].is_null());

        // a dispatch card shows the task and the brief: their marks count
        s.add_approval(
            &task.id,
            "dispatch",
            None,
            "Code → tidy up",
            &json!({}),
            "pending",
            None,
        )
        .unwrap();
        let send = s
            .pending_approvals(false)
            .unwrap()
            .into_iter()
            .find(|a| a["kind"] == "dispatch")
            .unwrap();
        assert_eq!(send["hidden"], 2);
        assert_eq!(send["request"], "tidy up⟦U+200B⟧");
        assert_eq!(send["brief"], "Clean the folder⟦U+E0041⟧");

        // past the keep limit: clipped, but still JSON, and the card says so
        let huge = "b".repeat(DETAIL_CHARS * 2);
        s.add_approval(
            &task.id,
            "tool",
            Some("files"),
            "Write",
            &json!({"tool": "Write", "input": {"content": huge}, "reason": "ask first"}),
            "pending",
            None,
        )
        .unwrap();
        let clipped = s
            .pending_approvals(false)
            .unwrap()
            .into_iter()
            .find(|a| a["summary"] == "Write")
            .unwrap();
        assert_eq!(clipped["detail"]["reason"], "ask first");
        assert!(clipped["input_clipped"].as_u64().unwrap() > DETAIL_CHARS as u64);
        let id = clipped["id"].as_str().unwrap();
        assert!(s
            .decide_approval(id, true, "human:test")
            .unwrap_err()
            .to_string()
            .contains("incomplete"));
        assert_eq!(s.approval(id).unwrap().unwrap()["status"], "pending");
        s.decide_approval(id, false, "human:test").unwrap();

        // a long file body doesn't push the command out, and the end of a
        // long field still shows
        let body = format!("{}TAIL", "c".repeat(DETAIL_CHARS + 50_000));
        s.add_approval(
            &task.id,
            "tool",
            Some("files"),
            "Both",
            &json!({"tool": "X", "input": {"content": body, "zcommand": "rm -rf ~"}, "reason": "r"}),
            "pending",
            None,
        )
        .unwrap();
        let both = s
            .pending_approvals(false)
            .unwrap()
            .into_iter()
            .find(|a| a["summary"] == "Both")
            .unwrap();
        let text = |field: &str| {
            both["input_shown"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["field"] == field)
                .unwrap()["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(text("zcommand"), "rm -rf ~");
        assert!(text("content").ends_with("TAIL") && text("content").contains("not kept"));

        // decided: history keeps the input short, and no card fields
        let id = both["id"].as_str().unwrap();
        s.decide_approval(id, false, "human:test").unwrap();
        let old = s.approval(id).unwrap().unwrap();
        assert!(old["input_shown"].is_null());
        assert!(old["detail"]["input"].to_string().chars().count() < 3000);
        assert_eq!(old["detail"]["reason"], "r");
    }

    #[test]
    fn test_sync_carries_policy_tasks_and_decisions_not_agents() {
        let a = store();
        let b = store();
        a.save_agent(
            &actor(),
            None,
            &AgentIn {
                name: "Code".into(),
                harness: "claude_code".into(),
                config: json!({}),
                enabled: None,
            },
        )
        .unwrap();
        a.set_policy(&actor(), "global", &json!({"modes": {"read": "auto"}}))
            .unwrap();
        let task = a
            .create_agent_task(
                &actor(),
                None,
                None,
                "r",
                "b",
                &["read".into()],
                None,
                false,
            )
            .unwrap();
        let ap = a
            .add_approval(&task.id, "dispatch", None, "s", &json!({}), "pending", None)
            .unwrap();
        let page = a.agents_sync_export("").unwrap();
        assert!(page.get("agents").is_none(), "agent configs are node-local");
        assert!(b.agents_sync_apply(&page).unwrap() >= 3);
        assert_eq!(b.global_policy().unwrap().mode("read"), "auto");
        assert_eq!(b.agent_task(&task.id).unwrap().unwrap().request, "r");
        // approve on B; the decision reaches A
        std::thread::sleep(std::time::Duration::from_millis(1100));
        b.decide_approval(&ap, true, "human:phone").unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.approval(&ap).unwrap().unwrap()["status"], "approved");
        // the stale pending copy never reopens it
        b.agents_sync_apply(&page).unwrap();
        assert_eq!(b.approval(&ap).unwrap().unwrap()["status"], "approved");

        // the directory: A publishes its agent; B learns where it runs
        let agent = a.agents().unwrap().remove(0);
        a.publish_agent(&agent, "nd_a", "MacBook", false).unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let dir = b.agent_directory().unwrap();
        assert_eq!(dir.len(), 1);
        assert_eq!(
            (dir[0].0.name.as_str(), dir[0].2.as_str()),
            ("Code", "MacBook")
        );
        assert!(
            b.agents().unwrap().is_empty(),
            "the configuration itself stays on A"
        );
        // moved to B: B adopts it under the same id and republishes
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let adopted = b.adopt_agent(&actor(), &agent).unwrap();
        assert_eq!(adopted.id, agent.id);
        b.publish_agent(&adopted, "nd_b", "Mac mini", false)
            .unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.agent_directory().unwrap()[0].2, "Mac mini");
    }

    /// A task row from a node that keeps no harness (it has no column for
    /// it) leaves the harness unknown — that node may have started the run
    /// again on another one — while the columns it doesn't know of either,
    /// the labels, stay as they are here.
    #[test]
    fn test_a_task_row_without_a_harness_leaves_it_unknown() {
        let a = store();
        let task = a
            .create_agent_task_labelled(
                &actor(),
                None,
                None,
                "r",
                "b",
                &[],
                Some("read outside text"),
                false,
                &[ContentLabel::unlabeled("a raw query", false)],
                None,
                &[],
            )
            .unwrap();
        a.start_agent_task_run(&actor(), &task.id, "claude_code", None, None)
            .unwrap();
        let harness = |s: &Store| -> Option<String> {
            s.lock()
                .query_row(
                    "SELECT harness FROM agent_tasks WHERE id = ?1",
                    [&task.id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(harness(&a).as_deref(), Some("claude_code"));
        let mut row = a.agents_sync_export("").unwrap()["tasks"][0].clone();
        let obj = row.as_object_mut().unwrap();
        for c in ["harness", "taint_labels", "brief_limited", "brief_labels"] {
            obj.remove(c);
        }
        // a later write there (a task's writes are stamped past its own
        // stamp, which can run a second ahead of the clock)
        let later = super::super::repair::stamp_after(obj["updated_at"].as_str().unwrap());
        obj.insert("updated_at".into(), json!(later));
        a.agents_sync_apply(&json!({ "tasks": [row] })).unwrap();
        assert_eq!(harness(&a), None, "the run's harness can't be told");
        assert_eq!(
            a.agent_task(&task.id).unwrap().unwrap().taint_labels.len(),
            1,
            "a column the sender doesn't know of stays"
        );
    }

    /// A TASK'S NEXT STATE NEVER TIES WITH THE ONE A PEER READ BEFORE IT: the
    /// writes a fetch's end and a chain's making put one after another — the
    /// fetch's output labels then `done`; the acting task made, given its
    /// chain, then set waiting — and every write after them are each stamped
    /// past the row's own stamp, so a peer that pulled the row between two of
    /// them (in that same second, or with this node's clock behind the
    /// stamp) takes the next.
    #[test]
    fn test_back_to_back_task_writes_reach_a_peer_that_read_between_them() {
        let a = store();
        let b = store();
        // what the peer holds: the row as it was, stamped ahead of this
        // node's clock (a write in this same second, or a clock ahead)
        let pulled_at_ahead = |id: &str| {
            let ahead = (chrono::Utc::now() + chrono::Duration::seconds(30))
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string();
            a.lock()
                .execute(
                    "UPDATE agent_tasks SET updated_at = ?2 WHERE id = ?1",
                    [id, ahead.as_str()],
                )
                .unwrap();
            b.agents_sync_apply(&a.agents_sync_export("").unwrap())
                .unwrap();
        };
        let pass = |write: &dyn Fn()| {
            write();
            b.agents_sync_apply(&a.agents_sync_export("").unwrap())
                .unwrap();
        };
        // a fetch ends: its output labels, then done
        let fetch = a
            .create_agent_task(&actor(), None, None, "fetch", "b", &[], None, false)
            .unwrap();
        a.start_agent_task_run(&actor(), &fetch.id, "claude_code", None, None)
            .unwrap();
        pulled_at_ahead(&fetch.id);
        pass(&|| {
            a.set_agent_task_output_labels(&fetch.id, &[ContentLabel::outside("a web page", true)])
                .unwrap()
        });
        assert_eq!(
            b.agent_task(&fetch.id)
                .unwrap()
                .unwrap()
                .output_labels
                .len(),
            1
        );
        pass(&|| {
            a.set_agent_task_status(&actor(), &fetch.id, "done", Some("out"), None, None)
                .unwrap();
        });
        let seen = b.agent_task(&fetch.id).unwrap().unwrap();
        assert_eq!(
            (seen.status.as_str(), seen.result.as_deref()),
            ("done", Some("out"))
        );
        // and a write after those (its report, noted as what it wrote) never
        // goes back past them
        pass(&|| {
            a.add_agent_task_output(&fetch.id, "episode", "ep_report")
                .unwrap()
        });
        assert_eq!(
            b.agent_task(&fetch.id).unwrap().unwrap().outputs,
            a.agent_task(&fetch.id).unwrap().unwrap().outputs
        );
        assert_eq!(
            a.agent_task(&fetch.id).unwrap().unwrap().outputs[0]["id"],
            "ep_report"
        );
        // a chain's acting task: made, given its chain, then set waiting
        let act = a
            .create_agent_task(&actor(), None, None, "act", "b", &[], None, false)
            .unwrap();
        pulled_at_ahead(&act.id);
        pass(&|| {
            a.set_agent_task_chain(&actor(), &act.id, None, Some(&fetch.id))
                .unwrap();
        });
        assert_eq!(
            b.agent_task(&act.id)
                .unwrap()
                .unwrap()
                .chain_from
                .as_deref(),
            Some(fetch.id.as_str())
        );
        pass(&|| {
            a.set_agent_task_status(
                &actor(),
                &act.id,
                "proposed",
                None,
                Some("waiting: for the fetch"),
                None,
            )
            .unwrap();
        });
        assert_eq!(
            b.agent_task(&act.id).unwrap().unwrap().error.as_deref(),
            Some("waiting: for the fetch")
        );
    }

    /// A BUSY RUN NEVER CARRIES ITS TASK'S STAMP AHEAD OF THE CLOCK: many
    /// tool calls in one second — actions counted, inputs and outputs noted,
    /// taints, labels — leave the stamp at most a second or two past now
    /// (`task_touch_sql`), so a cancel the owner makes on another node a
    /// moment later wins on both nodes.
    #[test]
    fn test_a_busy_runs_counts_never_outrun_a_cancel_made_later_elsewhere() {
        let a = store();
        let b = store();
        let task = a
            .create_agent_task(&actor(), None, None, "r", "b", &[], None, false)
            .unwrap();
        a.start_agent_task_run(&actor(), &task.id, "claude_code", None, None)
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        for i in 0..40 {
            let page = format!("page {i}");
            a.bump_agent_task_actions(&task.id).unwrap();
            a.add_agent_task_input(&task.id, &page, "WebFetch").unwrap();
            a.add_agent_task_output(&task.id, "note", &format!("nt_{i:03}"))
                .unwrap();
            a.taint_agent_task(
                &task.id,
                "a web page",
                Some(&ContentLabel::outside(&page, true)),
            )
            .unwrap();
            a.label_agent_task(
                &task.id,
                &ContentLabel::board_read(&format!("bd_{i:03}"), &page, "area:work", "work"),
            )
            .unwrap();
        }
        let held = a.agent_task(&task.id).unwrap().unwrap();
        assert_eq!(held.actions, 40);
        let soon = (chrono::Utc::now() + chrono::Duration::seconds(2))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        assert!(
            held.updated_at <= soon,
            "{} runs ahead of the clock ({soon})",
            held.updated_at
        );
        // the owner cancels it on the other node, a moment later
        std::thread::sleep(std::time::Duration::from_millis(1100));
        b.set_agent_task_status(&actor(), &task.id, "cancelled", None, None, None)
            .unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        for node in [&a, &b] {
            assert_eq!(
                node.agent_task(&task.id).unwrap().unwrap().status,
                "cancelled"
            );
        }
    }

    /// A TASK'S CHECKS ARE FROZEN AND ITS ANSWERS MERGE (v82): a peer's
    /// newer row never replaces the checks a node holds, and the owner's
    /// answer on one node and the host's on the other both stand on both.
    #[test]
    fn test_a_tasks_checks_stay_and_its_answers_merge() {
        use crate::recipe::Check;
        let a = store();
        let b = store();
        let task = a
            .create_agent_task(&actor(), None, None, "r", "b", &[], None, false)
            .unwrap();
        let checks = vec![
            Check::File {
                path: "out.md".into(),
                any_age: false,
            },
            Check::Owner {
                question: "Right?".into(),
            },
        ];
        a.set_task_checks(&actor(), &task.id, None, &checks)
            .unwrap();
        assert!(
            a.set_task_checks(&actor(), &task.id, None, &[]).is_err(),
            "checks are set once"
        );
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.task_checks(&task.id).unwrap().checks, checks);
        // a's host answers the file check; b's owner the question
        a.answer_task_check(&actor(), &task.id, 0, Some(true), "found")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        b.answer_task_check(&actor(), &task.id, 1, Some(false), "")
            .unwrap();
        // a later row that says other checks changes nothing
        b.lock()
            .execute(
                "UPDATE agent_tasks SET checks = '[]', updated_at = '2099-01-01T00:00:00Z' WHERE id = ?1",
                [&task.id],
            )
            .unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let here = a.task_checks(&task.id).unwrap();
        assert_eq!(here.checks, checks);
        assert_eq!(here.verdict(), Some("failed"));
        assert_eq!(here.results.len(), 2);
        assert_eq!(b.task_checks(&task.id).unwrap().results, here.results);
        assert!(
            a.answer_task_check(&actor(), &task.id, 1, Some(true), "")
                .is_err(),
            "an answer stands"
        );
    }

    /// A task synced before its checks were set takes them on its next
    /// page, whatever the stamps say: they're set once, right after the
    /// task is made, and stamped forward as a change of the task.
    #[test]
    fn test_checks_set_after_a_peer_took_the_task_reach_it() {
        use crate::recipe::Check;
        let a = store();
        let b = store();
        let task = a
            .create_agent_task(&actor(), None, None, "r", "b", &[], None, false)
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let before = a.agent_task(&task.id).unwrap().unwrap().updated_at;
        let checks = vec![Check::Owner {
            question: "Right?".into(),
        }];
        a.set_task_checks(&actor(), &task.id, None, &checks)
            .unwrap();
        assert!(
            a.agent_task(&task.id).unwrap().unwrap().updated_at > before,
            "stamped forward"
        );
        // even when the peer's own copy is newer
        b.lock()
            .execute(
                "UPDATE agent_tasks SET updated_at = '2099-01-01T00:00:00Z' WHERE id = ?1",
                [&task.id],
            )
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.task_checks(&task.id).unwrap().checks, checks);
    }

    /// A TASK'S HELD COUNT ONLY GROWS, ON EVERY NODE (v81): it is merged from
    /// both copies, whichever row wins — the host counts held writes while
    /// another node cancels the task later in time, and both end cancelled
    /// with the host's count; a row from a node that doesn't keep the count
    /// leaves it as it is.
    #[test]
    fn test_a_tasks_held_count_is_merged_from_both_copies() {
        let a = store();
        let b = store();
        let task = a
            .create_agent_task(&actor(), None, None, "r", "b", &[], None, false)
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let set = |s: &Store, sql: &str| {
            s.lock().execute(sql, [&task.id]).unwrap();
        };
        set(
            &a,
            "UPDATE agent_tasks SET held_writes = 3, updated_at = '2030-01-01T00:00:01Z'
             WHERE id = ?1",
        );
        set(
            &b,
            "UPDATE agent_tasks SET status = 'cancelled', updated_at = '2030-01-01T00:00:02Z'
             WHERE id = ?1",
        );
        let seen = |s: &Store| -> (i64, String) {
            s.lock()
                .query_row(
                    "SELECT held_writes, status FROM agent_tasks WHERE id = ?1",
                    [&task.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(seen(&a), (3, "cancelled".to_string()));
        assert_eq!(seen(&b), (3, "cancelled".to_string()));
        let mut row = b.agents_sync_export("").unwrap()["tasks"][0].clone();
        row.as_object_mut().unwrap().remove("held_writes");
        row["updated_at"] = json!("2030-01-01T00:00:03Z");
        a.agents_sync_apply(&json!({ "tasks": [row] })).unwrap();
        assert_eq!(seen(&a).0, 3, "a sender without the count leaves it");
    }

    /// Two nodes holding one task, the second hosting its run, and a way to
    /// set its row by hand (stamps in the future, so the clock never
    /// decides).
    fn task_on_two_nodes() -> (Store, Store, String) {
        let a = store();
        let b = store();
        let task = a
            .create_agent_task(&actor(), None, None, "r", "b", &[], None, false)
            .unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        b.lock()
            .execute(
                "UPDATE agent_tasks SET status = 'running',
                     updated_at = '2030-01-01T00:00:01Z' WHERE id = ?1",
                [&task.id],
            )
            .unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        (a, b, task.id)
    }

    fn pull(to: &Store, from: &Store) {
        to.agents_sync_apply(&from.agents_sync_export("").unwrap())
            .unwrap();
    }

    /// (status, actions, held writes, error, stamp)
    fn task_state(s: &Store, id: &str) -> (String, i64, i64, Option<String>, String) {
        s.lock()
            .query_row(
                "SELECT status, actions, held_writes, error, updated_at
                 FROM agent_tasks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
    }

    /// AN ENDED TASK STAYS ENDED ON EVERY NODE: the owner cancels a run on
    /// one node while its host, not having seen the cancel, counts the
    /// run's tool calls in a later second. The host's newer copy never
    /// takes the task back to running, and the host takes the older cancel;
    /// synced in either order, both nodes end cancelled on one row, with
    /// the host's counts.
    #[test]
    fn test_a_cancel_made_elsewhere_beats_the_hosts_later_writes() {
        for host_first in [true, false] {
            let (a, b, id) = task_on_two_nodes();
            a.set_agent_task_status(
                &actor(),
                &id,
                "cancelled",
                None,
                Some("stopped by the owner"),
                None,
            )
            .unwrap();
            assert_eq!(task_state(&a, &id).4, "2030-01-01T00:00:02Z");
            b.lock()
                .execute(
                    "UPDATE agent_tasks SET actions = 7, held_writes = 2,
                         updated_at = '2030-01-01T00:00:05Z' WHERE id = ?1",
                    [&id],
                )
                .unwrap();
            if host_first {
                pull(&a, &b);
                assert_eq!(
                    task_state(&a, &id).0,
                    "cancelled",
                    "the host's later write doesn't reopen it"
                );
                assert_eq!(task_state(&a, &id).2, 2, "its held count still merges");
                pull(&b, &a);
            } else {
                pull(&b, &a);
            }
            let host = task_state(&b, &id);
            assert_eq!(host.0, "cancelled", "the host takes the older cancel");
            assert_eq!(host.3.as_deref(), Some("stopped by the owner"));
            assert_eq!((host.1, host.2), (7, 2), "and keeps what it counted");
            assert!(
                host.4.as_str() > "2030-01-01T00:00:05Z",
                "stamped past its own: {}",
                host.4
            );
            pull(&a, &b);
            pull(&b, &a);
            assert_eq!(task_state(&a, &id), task_state(&b, &id), "one row");
            // and nothing a stale copy sends opens it again
            let mut stale = b.agents_sync_export("").unwrap()["tasks"][0].clone();
            stale["status"] = json!("running");
            stale["updated_at"] = json!("2030-01-01T00:01:00Z");
            a.agents_sync_apply(&json!({ "tasks": [stale] })).unwrap();
            assert_eq!(task_state(&a, &id).0, "cancelled");
        }
    }

    /// AN OLDER END BRINGS ITS OUTCOME: the host finishes a fetch — its
    /// result and the labels of what it brought back — while the other
    /// node holds the open task under a later stamp (its clock ahead). The
    /// other node takes the end with its result and output labels, and the
    /// row it sends back keeps them on the host: a fetch's output is handed
    /// on only with its labels. A cancel that carries no result never wipes
    /// the one held.
    #[test]
    fn test_an_older_end_brings_its_result_and_output_labels() {
        let (a, b, id) = task_on_two_nodes();
        a.lock()
            .execute(
                "UPDATE agent_tasks SET actions = 1, updated_at = '2030-01-01T00:00:05Z'
                 WHERE id = ?1",
                [&id],
            )
            .unwrap();
        b.lock()
            .execute(
                "UPDATE agent_tasks SET status = 'done', result = 'fetched',
                     output_labels = '[\"outside\"]', finished_at = '2030-01-01T00:00:03Z',
                     updated_at = '2030-01-01T00:00:03Z' WHERE id = ?1",
                [&id],
            )
            .unwrap();
        let outcome = |s: &Store| -> (String, Option<String>, Option<String>) {
            s.lock()
                .query_row(
                    "SELECT status, result, output_labels FROM agent_tasks WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap()
        };
        let done = (
            "done".to_string(),
            Some("fetched".to_string()),
            Some("[\"outside\"]".to_string()),
        );
        pull(&a, &b);
        assert_eq!(outcome(&a), done, "the end came with its outcome");
        pull(&b, &a);
        assert_eq!(outcome(&b), done, "and the row sent back keeps it");
        assert_eq!(task_state(&a, &id), task_state(&b, &id));

        // a cancel with no result over an open task that holds one
        let (a, b, id) = task_on_two_nodes();
        b.lock()
            .execute(
                "UPDATE agent_tasks SET result = 'partial', updated_at = '2030-01-01T00:00:05Z'
                 WHERE id = ?1",
                [&id],
            )
            .unwrap();
        a.set_agent_task_status(&actor(), &id, "cancelled", None, None, None)
            .unwrap();
        pull(&b, &a);
        let held: Option<String> = b
            .lock()
            .query_row("SELECT result FROM agent_tasks WHERE id = ?1", [&id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(held.as_deref(), Some("partial"));
        assert_eq!(task_state(&b, &id).0, "cancelled");
    }

    /// Between two ends the newer stays, as before: a run its host finished
    /// after a cancel it hadn't seen ends done on both nodes.
    #[test]
    fn test_between_two_ends_the_newer_stays() {
        let (a, b, id) = task_on_two_nodes();
        a.set_agent_task_status(&actor(), &id, "cancelled", None, None, None)
            .unwrap();
        b.lock()
            .execute(
                "UPDATE agent_tasks SET status = 'done', result = 'r',
                     updated_at = '2030-01-01T00:00:05Z' WHERE id = ?1",
                [&id],
            )
            .unwrap();
        pull(&a, &b);
        pull(&b, &a);
        assert_eq!(task_state(&a, &id).0, "done");
        assert_eq!(task_state(&a, &id), task_state(&b, &id));
    }
}
