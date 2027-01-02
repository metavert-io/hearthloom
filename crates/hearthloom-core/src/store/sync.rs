//! Hybrid peer sync, the export half (deployment modes doctrine,
//! 2026-07-11). Law #1 is the sync protocol: only EPISODES move —
//! append-only, deterministic ids (hash of source+source_ref), so
//! replication is idempotent in both directions and echo-back is a
//! no-op. Each node rebuilds its own derived state.
//!
//! A user's OWN peers are FULL REPLICAS — private included (Jon's
//! 2026-07-11 reversal: a privacy relabel must take effect on every
//! node; both nodes vault-lock it). The boundary where private can
//! never go is the FRIEND surface (store/network.rs). Scope changes
//! replicate via scope_changed_at LWW exchange.
//!
//! v1 simplifications, recorded in the design log: edges don't sync
//! (bi-temporal merge needs its own design; the graph skeleton travels
//! as entity refs and each side re-links), identity-attribute claims
//! stay home, and a synced episode's write-actor on the receiving node
//! is `peer:<name>` (original actors remain in the origin's record).

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;

use super::{Actor, Store};
use crate::ingest::{EntityRef, EpisodeDraft};
use crate::paths::Home;
use crate::time::{now_utc, EventTime, TimeUncertainty};

fn b64(bytes: &[u8]) -> String {
    // minimal base64 (no dep in core): standard alphabet, padded
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            A[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            A[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let clean: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// The tables the operational mirror replicates (multi-master per-row
/// merge — see `apply_operational`). Shared by `export_operational`,
/// `apply_operational`,
/// and `operational_count` so the progress denominator can never
/// drift from what actually ships.
/// Columns that are each node's own and never mirror (0.5.91). A goal's
/// watch progress (`last_seq` counts THAT node's episodes) and a note's
/// view counter change without `updated_at`, so once a hub had two spokes
/// each overwrote the other's copy there on every cycle (the "mirrored":3
/// of three goals) — and a goal could skip or recheck episodes by another
/// node's numbers. Not sent, ignored when an older peer sends them, and
/// kept as they are when a row is replaced.
const NODE_LOCAL_COLUMNS: &[(&str, &[&str])] = &[
    ("intents", &["last_seq", "last_checked"]),
    ("notes_index", &["views"]),
    ("agent_todos", &["moved_at"]),
];

fn node_local(table: &str, column: &str) -> bool {
    NODE_LOCAL_COLUMNS
        .iter()
        .any(|(t, cols)| *t == table && cols.contains(&column))
}

/// A stored value as the mirror carries it.
fn sql_to_json(v: rusqlite::types::Value) -> serde_json::Value {
    match v {
        rusqlite::types::Value::Null => serde_json::Value::Null,
        rusqlite::types::Value::Integer(n) => serde_json::json!(n),
        rusqlite::types::Value::Real(f) => serde_json::json!(f),
        rusqlite::types::Value::Text(t) => serde_json::json!(t),
        rusqlite::types::Value::Blob(b) => serde_json::json!(format!("__b64__{}", b64(&b))),
    }
}

/// One row's mirrored columns, keys sorted: what two nodes compare when
/// their copies carry the same timestamp.
fn canonical(obj: &serde_json::Map<String, serde_json::Value>) -> String {
    let sorted: std::collections::BTreeMap<&String, &serde_json::Value> = obj.iter().collect();
    serde_json::to_string(&sorted).unwrap_or_default()
}

const OPERATIONAL_TABLES: &[&str] = &[
    "notes_index",
    // v79: a board's entries ride the notes mirror, one row per entry (LWW
    // by updated_at): two nodes' agents adding to one board both keep
    // theirs, where a whole-file copy would keep one
    "board_entries",
    "tasks",
    // v86: tasks agents made (store own_tasks.rs), beside the owner's list
    "agent_todos",
    // v91: what the owner told an agent (store guidance.rs): said on any
    // node, gone by wherever the agent runs or answers
    "agent_guidance",
    // v63: what waits on the owner in their mail, and their mail rules
    "mail_threads",
    "mail_rules",
    // v64: what embers watch for in the mail, and how much of it they see
    "mail_watches",
    "mail_ember_views",
    // v65: reply drafts — asked for anywhere, written where Gmail is watched
    "mail_drafts",
    // v68: the sources the owner says are theirs — the taint checks read
    // them on every node, so every node must hold the same list
    "owned_sources",
    // v78: standing orders — the owner's, edited on any node, run on the
    // one that hosts the order's agent (its runs are agent tasks, which
    // sync on the agents leg)
    "orders",
    // v46: item shares mirror between a user's own peers so a share
    // flagged on either node is served by the always-on one (shares
    // name the friend; they bite wherever a grant by that name lives).
    // GRANTS deliberately do NOT mirror: a grant pairs with the friend
    // KEY minted on that node (api_keys are node-local), and the table's
    // PK is `friend` not `id`, so the mirror's LWW gate can't protect it.
    // v84's oauth_clients / oauth_tokens never mirror either (nor ride any
    // leg): they are credentials for a key minted on this node, valid only
    // on the node that issued them.
    "shared_items",
    "task_templates",
    "intents",
    "goal_projects",
    "self_model",
    "privacy_rules",
    "standing_queries",
    // v37: the rename audit trail rides the mirror; the receiver
    // REPLAYS it against its own entities by (type, from_name) —
    // entity ids differ across peers (the relationships_by_name
    // precedent). Append-only, so replay is idempotent.
    "entity_renames",
];

/// The journaled operational kinds: (entity_kind, table, LWW timestamp
/// expression — not every table has updated_at). Consulted by the
/// journal-sync tombstone leg (`apply_journal`) and by the mirror's
/// resurrection gate in `apply_operational`; a kind absent here has its
/// entry stored but no row effect applied (wire-compat with a newer
/// peer that journals kinds this build doesn't know).
const JOURNALED_KINDS: &[(&str, &str, &str)] = &[
    ("task", "tasks", "COALESCE(updated_at, created_at, '')"),
    (
        "agent_todo",
        "agent_todos",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "agent_guidance",
        "agent_guidance",
        "COALESCE(updated_at, created_at, '')",
    ),
    ("shared_item", "shared_items", "COALESCE(created_at, '')"),
    (
        "note",
        "notes_index",
        "COALESCE(updated_at, created_at, '')",
    ),
    ("intent", "intents", "COALESCE(created_at, '')"),
    (
        "mail_thread",
        "mail_threads",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "mail_rule",
        "mail_rules",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "mail_watch",
        "mail_watches",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "mail_ember_view",
        "mail_ember_views",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "mail_draft",
        "mail_drafts",
        "COALESCE(updated_at, created_at, '')",
    ),
    ("privacy_rule", "privacy_rules", "COALESCE(created_at, '')"),
    (
        "owned_source",
        "owned_sources",
        "COALESCE(updated_at, created_at, '')",
    ),
    (
        "self_model",
        "self_model",
        "COALESCE(updated_at, created_at, '')",
    ),
    ("order", "orders", "COALESCE(updated_at, created_at, '')"),
    // v79: a board's entries, each with its writer (store coordination.rs)
    (
        "board_entry",
        "board_entries",
        "COALESCE(updated_at, created_at, '')",
    ),
];

fn journaled_kind(kind: &str) -> Option<(&'static str, &'static str)> {
    JOURNALED_KINDS
        .iter()
        .find(|(k, _, _)| *k == kind)
        .map(|(_, table, ts)| (*table, *ts))
}

fn journaled_table(table: &str) -> Option<&'static str> {
    JOURNALED_KINDS
        .iter()
        .find(|(_, t, _)| *t == table)
        .map(|(k, _, _)| *k)
}

/// One page of the export feed: ingest-ready drafts plus the cursor to
/// ask for next (the LAST row's rowid; hand it back as `after`).
#[derive(Debug)]
pub struct SyncPage {
    pub episodes: Vec<EpisodeDraft>,
    /// Where each episode came from (v61), sent beside the drafts so the
    /// receiver can record it; an older receiver ignores the field.
    pub origins: Vec<super::provenance::Origin>,
    pub next_cursor: i64,
    /// True when there was nothing past `after`.
    pub drained: bool,
}

impl Store {
    /// Episodes after `after` (an episodes.rowid cursor), as drafts a
    /// peer can POST straight into /v1/ingest, leaving out everything a
    /// peer sent this node — what a spoke pushes to its hub. Bodies are
    /// re-read from raw/ outside the store lock.
    pub fn sync_export(&self, home: &Home, after: i64, limit: usize) -> Result<SyncPage> {
        self.sync_export_for(home, after, limit, None)
    }

    /// `sync_export` for one asking peer (a hub serving a spoke's pull,
    /// `requester` = the name of the key it asks with): only what THAT
    /// peer sent is left out, so another spoke's episodes relay through
    /// the hub. Before 0.5.74 a hub re-exported nothing a peer had sent,
    /// so the laptop's episodes never reached a second spoke (the
    /// journal's echo guard, `journal_export_for`, already worked this
    /// way). Episodes page by this node's own rowid, so a relayed row
    /// gets a fresh place in every spoke's cursor.
    pub fn sync_export_for(
        &self,
        home: &Home,
        after: i64,
        limit: usize,
        requester: Option<&str>,
    ) -> Result<SyncPage> {
        struct Row {
            rowid: i64,
            id: String,
            source: String,
            source_ref: String,
            kind: String,
            title: String,
            event_time: Option<String>,
            tz_offset_minutes: Option<i64>,
            time_uncertainty: String,
            trust: String,
            scope: String,
            content_ref: Option<String>,
        }
        let rows: Vec<Row> = {
            let conn = self.lock();
            // The echo guard: never hand a peer back what it sent us (the
            // asking peer's own rows, or — pushing to a hub — every row a
            // peer sent). Since 2026-07-11 (Jon): a user's OWN peers are
            // full replicas — private included, vault-locked on both
            // sides. Only the FRIEND surface excludes private.
            let echo_guard = match requester {
                Some(_) => "actor != ?3",
                None => "actor NOT LIKE 'peer:%' AND ?3 = ''",
            };
            let requester_actor = requester.map(|r| format!("peer:{r}")).unwrap_or_default();
            let mut stmt = conn.prepare(&format!(
                "SELECT rowid, id, source, source_ref, kind, title, event_time,
                        tz_offset_minutes, time_uncertainty, trust, scope, content_ref
                 FROM episodes /* all-episodes: peer sync carries every episode; a retirement travels as its own event */
                 WHERE rowid > ?1 AND {echo_guard}
                 ORDER BY rowid LIMIT ?2"
            ))?;
            let mapped = stmt.query_map(
                rusqlite::params![after, limit as i64, requester_actor],
                |row| {
                    Ok(Row {
                        rowid: row.get(0)?,
                        id: row.get(1)?,
                        source: row.get(2)?,
                        source_ref: row.get(3)?,
                        kind: row.get(4)?,
                        title: row.get(5)?,
                        event_time: row.get(6)?,
                        tz_offset_minutes: row.get(7)?,
                        time_uncertainty: row.get(8)?,
                        trust: row.get(9)?,
                        scope: row.get(10)?,
                        content_ref: row.get(11)?,
                    })
                },
            )?;
            mapped.collect::<std::result::Result<Vec<_>, _>>()?
        };
        // entity refs per episode — a second short lock, then file reads
        // happen with no lock held at all.
        let mut episodes = Vec::with_capacity(rows.len());
        let mut origins = Vec::with_capacity(rows.len());
        let mut next_cursor = after;
        for row in rows {
            next_cursor = row.rowid;
            if let Some(origin) = super::provenance::origin_on(&self.lock(), &row.id)? {
                origins.push(origin);
            }
            let entities: Vec<EntityRef> = {
                let conn = self.lock();
                let mut stmt = conn.prepare(
                    "SELECT e.type, e.name, ee.role
                     FROM episode_entities ee JOIN entities e ON e.id = ee.entity_id /* all-episodes: peer sync carries every episode; a retirement travels as its own event */
                     WHERE ee.episode_id = ?1 AND e.scope != 'private' LIMIT 50",
                )?;
                let refs = stmt.query_map([&row.id], |r| {
                    Ok(EntityRef {
                        entity_type: r.get(0)?,
                        name: r.get(1)?,
                        attributes: vec![],
                        role: r.get(2)?,
                    })
                })?;
                refs.collect::<std::result::Result<Vec<_>, _>>()?
            };
            let body = row
                .content_ref
                .as_deref()
                .and_then(|content_ref| home.read_raw(content_ref))
                .unwrap_or_default();
            episodes.push(EpisodeDraft {
                source: row.source,
                source_ref: row.source_ref,
                kind: row.kind,
                title: row.title,
                body,
                event_time: EventTime {
                    utc: row.event_time,
                    tz_offset_minutes: row.tz_offset_minutes.map(|m| m as i32),
                    uncertainty: TimeUncertainty::parse(&row.time_uncertainty)
                        .unwrap_or(TimeUncertainty::Unknown),
                },
                trust: row.trust,
                scope: Some(row.scope),
                entities,
                edges: vec![],
            });
        }
        Ok(SyncPage {
            drained: episodes.is_empty(),
            episodes,
            origins,
            next_cursor,
        })
    }

    /// Scope changes stamped after `since` (RFC3339), for LWW exchange
    /// between a user's own peers. Bounded: only rows whose scope was
    /// ever corrected carry a stamp.
    /// The relay cursor after `scope_changes_since(since)` (v57).
    pub fn scope_changes_cursor(&self, since: &str) -> Result<String> {
        let conn = self.lock();
        super::page_cursor(&conn, "scope_synced_at",
            "FROM episodes WHERE scope_changed_at IS NOT NULL AND scope_synced_at > ?1 /* all-episodes: peer sync carries every episode; a retirement travels as its own event */", since, 5000)
    }

    pub fn scope_changes_since(&self, since: &str) -> Result<Vec<(String, String, String)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, scope, scope_changed_at FROM episodes /* all-episodes: peer sync carries every episode; a retirement travels as its own event */
             WHERE scope_changed_at IS NOT NULL AND scope_synced_at > ?1
             ORDER BY scope_synced_at LIMIT 5000",
        )?;
        let rows = stmt.query_map([since], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Apply a peer's scope changes: last writer wins per episode; a
    /// change is applied only when strictly newer than our own stamp. A
    /// newer stamp is taken even when the label is the same: it is the
    /// time of the latest decision, which a private label spreads with
    /// (and the nodes this one passes changes on to need).
    pub fn apply_scope_changes(
        &self,
        actor: &Actor,
        changes: &[(String, String, String)],
    ) -> Result<usize> {
        let conn = self.lock();
        let mut applied = 0usize;
        let mut private = Vec::new();
        for (id, scope, ts) in changes {
            // `scope` stays in the SET list: the relay stamp follows it
            let changed = conn.execute(
                "UPDATE episodes SET scope = ?2, scope_changed_at = ?3
                 WHERE id = ?1 AND COALESCE(scope_changed_at, '') < ?3",
                rusqlite::params![id, scope, ts],
            )?;
            if changed > 0 {
                applied += 1;
                super::record_mutation(
                    &conn,
                    actor,
                    "scope_synced",
                    &format!("scope_synced:{id}:{ts}"),
                    &serde_json::json!({"episode": id, "scope": scope, "ts": ts}),
                )?;
            }
            if scope == "private" {
                private.push(id.clone());
            }
        }
        // a day or session private on the sender is private in every copy
        // here, including copies the sender doesn't hold
        applied += super::growing::spread_private(&conn, actor, &private)?;
        Ok(applied)
    }

    /// Full operational-state mirror (multi-master: both peers export and
    /// merge — see `apply_operational` for the LWW reconciliation): the
    /// tables that make the remote's dashboard and
    /// Ask whole — notes (with file bodies), tasks, templates, goals,
    /// self-model, privacy rules, standing queries. Verbatim rows (ids
    /// included) so intra-table references stay consistent;
    /// relationships travel by entity NAME because entity ids are
    /// minted per-node. Mentions indexes are rebuilt remotely later
    /// (v2) — the one known gap.
    pub fn export_operational(&self, home: &Home) -> Result<serde_json::Value> {
        let conn = self.lock();
        let mut out = serde_json::Map::new();
        for table in OPERATIONAL_TABLES {
            let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
            let cols: Vec<String> = stmt.column_names().map(String::from).collect();
            let rows = stmt.query_map([], |row| {
                let mut obj = serde_json::Map::new();
                for (i, col) in cols.iter().enumerate() {
                    if node_local(table, col) {
                        continue;
                    }
                    let v: rusqlite::types::Value = row.get(i)?;
                    obj.insert(col.clone(), sql_to_json(v));
                }
                Ok(serde_json::Value::Object(obj))
            })?;
            out.insert(
                table.to_string(),
                serde_json::Value::Array(rows.collect::<std::result::Result<_, _>>()?),
            );
        }
        // relationships by NAME (entity ids are per-node)
        let rels: Vec<serde_json::Value> = {
            let mut stmt = conn.prepare(
                "SELECT e.name, e.type, r.id, r.kind, r.origin, r.status, r.note,
                        r.t_valid, r.t_invalid, r.created_at, r.updated_at
                 FROM relationships r JOIN entities e ON e.id = r.entity_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(json!({
                    "name": row.get::<_, String>(0)?, "type": row.get::<_, String>(1)?,
                    "id": row.get::<_, String>(2)?, "kind": row.get::<_, String>(3)?,
                    "origin": row.get::<_, String>(4)?, "status": row.get::<_, String>(5)?,
                    "note": row.get::<_, Option<String>>(6)?,
                    "t_valid": row.get::<_, Option<String>>(7)?,
                    "t_invalid": row.get::<_, Option<String>>(8)?,
                    "created_at": row.get::<_, String>(9)?,
                    "updated_at": row.get::<_, String>(10)?,
                }))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        out.insert(
            "relationships_by_name".into(),
            serde_json::Value::Array(rels),
        );
        drop(conn);
        // note FILE bodies ride along, keyed by notes_index slug/path
        let notes_dir = home.root().join("notes");
        let mut files = serde_json::Map::new();
        if let Ok(entries) = std::fs::read_dir(&notes_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().map(|e| e == "md").unwrap_or(false) {
                    if let (Some(name), Ok(body)) = (
                        entry.file_name().to_str().map(String::from),
                        std::fs::read_to_string(entry.path()),
                    ) {
                        files.insert(name, serde_json::json!(body));
                    }
                }
            }
        }
        out.insert("note_files".into(), serde_json::Value::Object(files));
        Ok(serde_json::Value::Object(out))
    }

    /// Apply the mirror: a MULTI-MASTER per-row merge inside one
    /// transaction, then write note files. Each sender row is upserted by
    /// `id` under last-writer-wins (by updated_at, else created_at); rows
    /// present only on the receiver are kept (no DELETE). Both nodes are
    /// authoritative — a task created/completed on either side reconciles
    /// with the other rather than clobbering it. (Hard deletes don't
    /// propagate — soft-delete via status is the tombstone; a future rev
    /// can add real tombstones for purge.)
    pub fn apply_operational(&self, home: &Home, state: &serde_json::Value) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut applied = 0usize;
        let mut boards: std::collections::BTreeSet<String> = Default::default();
        // the notes whose row was written
        let mut notes: Vec<String> = Vec::new();
        let notes_dir = home.root().join("notes");
        std::fs::create_dir_all(&notes_dir).ok();
        for (table, rows) in state.as_object().into_iter().flatten() {
            // `llm` is the Phase-5 key-sync envelope (provider + sealed key +
            // clear tier models), handled by the daemon's /v1/sync/operational
            // receiver — never a table to replace-all.
            if table == "note_files" || table == "relationships_by_name" || table == "llm" {
                continue;
            }
            if !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            // Wire-compat: a table this build doesn't know (a newer peer
            // during the dual-deploy window) is skipped, never a failed
            // mirror — feature-detect-and-degrade per op.
            let known: bool = tx
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table.as_str()],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if !known {
                continue;
            }
            let Some(rows) = rows.as_array() else {
                continue;
            };
            // a column this build doesn't have (a newer peer added it) is
            // ignored, never a failed mirror — wire-compat, per field
            let columns: std::collections::HashSet<String> = {
                let mut stmt = tx.prepare(&format!("PRAGMA table_info({table})"))?;
                let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
                names.collect::<std::result::Result<_, _>>()?
            };
            // Multi-master MERGE (never replace-all): both nodes are
            // authoritative, so upsert each sender row by its `id` primary
            // key under last-writer-wins, and NEVER delete — rows that exist
            // only on the receiver survive. A task created/completed on
            // either node reconciles instead of clobbering the other's.
            for row in rows {
                let Some(obj) = row.as_object() else { continue };
                let stripped: serde_json::Map<String, serde_json::Value> = obj
                    .iter()
                    .filter(|(k, _)| !node_local(table, k) && columns.contains(k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let (stripped, ends) = if table == "agent_todos" {
                    match super::own_tasks::meet_in(&tx, stripped)? {
                        Some(met) => met,
                        None => continue,
                    }
                } else {
                    (stripped, false)
                };
                let obj = &stripped;
                // LWW gate: if our local row is strictly newer (by updated_at,
                // else created_at), keep it and skip the sender's stale copy.
                // ts_col comes from the row's own keys, so it always names a
                // real column of `table` (which is already validated
                // alphanumeric above) — no injection surface.
                let ts_col = if obj.contains_key("updated_at") {
                    Some("updated_at")
                } else if obj.contains_key("created_at") {
                    Some("created_at")
                } else {
                    None
                };
                // Resurrection gate (v43 Phase 3): a local delete-tombstone
                // in the journal at-or-after the sender's stamp means this
                // row was purged HERE more recently than the sender's copy —
                // skip it, or this snapshot mirror would re-insert what the
                // journal tombstone leg just removed. A sender copy NEWER
                // than the tombstone (edited after the purge elsewhere)
                // still applies — multi-master, both directions.
                if let (Some(id), Some(kind)) = (
                    obj.get("id").and_then(|v| v.as_str()),
                    journaled_table(table),
                ) {
                    let sender_ts = ts_col
                        .and_then(|c| obj.get(c).and_then(|v| v.as_str()))
                        .unwrap_or("");
                    let tomb: Option<String> = tx
                        .query_row(
                            "SELECT ts FROM op_journal
                             WHERE entity_kind = ?1 AND entity_id = ?2 AND op = 'delete'
                             ORDER BY ts DESC LIMIT 1",
                            [kind, id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    // (one an agent made is deleted only once it ended, and
                    // stays ended whatever a peer did to it since)
                    if tomb.is_some_and(|t| table == "agent_todos" || t.as_str() >= sender_ts) {
                        continue;
                    }
                }
                if let (Some(id), Some(ts_col)) = (obj.get("id").and_then(|v| v.as_str()), ts_col) {
                    let sender_ts = obj.get(ts_col).and_then(|v| v.as_str()).unwrap_or("");
                    // get as Option<String> so a NULL timestamp value (not just
                    // a missing row) resolves to None rather than erroring —
                    // a local row with no timestamp has no basis to win.
                    let local_ts: Option<String> = tx
                        .query_row(
                            &format!("SELECT {ts_col} FROM {table} WHERE id = ?1"),
                            [id],
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()?
                        .flatten();
                    if let Some(local) = local_ts {
                        // `ends`: an ended copy over an open one, whatever the
                        // stamps (own_tasks.rs `meet_in`)
                        if local.as_str() > sender_ts && !ends {
                            continue; // our copy is newer — keep it
                        }
                        // The same stamp, different contents: every node
                        // keeps the same one (the greater canonical form),
                        // so a tie settles instead of two spokes trading
                        // their copies at the hub forever (0.5.91).
                        // (only where the stamp is a real `updated_at`: a
                        // table that falls back to `created_at` can't tell an
                        // edit from a tie, so its incoming copy still wins)
                        if ts_col == "updated_at" && local.as_str() == sender_ts && !ends {
                            let cols: Vec<&String> = obj.keys().collect();
                            let mine: Option<serde_json::Map<String, serde_json::Value>> = tx
                                .query_row(
                                    &format!(
                                        "SELECT {} FROM {table} WHERE id = ?1",
                                        cols.iter()
                                            .map(|c| c.as_str())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ),
                                    [id],
                                    |r| {
                                        let mut m = serde_json::Map::new();
                                        for (i, c) in cols.iter().enumerate() {
                                            m.insert(
                                                (*c).clone(),
                                                sql_to_json(r.get::<_, rusqlite::types::Value>(i)?),
                                            );
                                        }
                                        Ok(m)
                                    },
                                )
                                .optional()?;
                            if let Some(mine) = mine {
                                // a field added lately that one copy lacks
                                // was never known where it was made: the
                                // copy that has it stays, on every node
                                let has = |row: &serde_json::Map<String, serde_json::Value>| {
                                    row.values().filter(|v| !v.is_null()).count()
                                };
                                if (has(obj), canonical(obj)) <= (has(&mine), canonical(&mine)) {
                                    continue;
                                }
                            }
                        }
                    }
                }
                let cols: Vec<&String> = obj.keys().collect();
                let placeholders: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
                let sql = format!(
                    "INSERT OR REPLACE INTO {table} ({}) VALUES ({})",
                    cols.iter()
                        .map(|c| c.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    placeholders.join(", ")
                );
                let params: Vec<rusqlite::types::Value> = cols
                    .iter()
                    .map(|c| match &obj[c.as_str()] {
                        serde_json::Value::Null => rusqlite::types::Value::Null,
                        serde_json::Value::Number(n) if n.is_i64() => {
                            rusqlite::types::Value::Integer(n.as_i64().unwrap())
                        }
                        serde_json::Value::Number(n) => {
                            rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
                        }
                        serde_json::Value::Bool(b) => rusqlite::types::Value::Integer(*b as i64),
                        serde_json::Value::String(t) if t.starts_with("__b64__") => {
                            rusqlite::types::Value::Blob(
                                b64_decode(&t["__b64__".len()..]).unwrap_or_default(),
                            )
                        }
                        other => rusqlite::types::Value::Text(
                            other
                                .as_str()
                                .map(String::from)
                                .unwrap_or_else(|| other.to_string()),
                        ),
                    })
                    .collect();
                // The same version we already hold: no write, not counted.
                // Re-applying unchanged rows made every mirror pull report
                // thousands of "changes" and touch the bus, which scheduled
                // the next sync — 0.5.68's ten-second loop on the laptop.
                let same_sql = format!(
                    "SELECT 1 FROM {table} WHERE {} LIMIT 1",
                    cols.iter()
                        .enumerate()
                        .map(|(i, c)| if c.as_str() == "id" {
                            format!("id = ?{}", i + 1)
                        } else {
                            format!("{c} IS ?{}", i + 1)
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ")
                );
                if tx
                    .query_row(&same_sql, rusqlite::params_from_iter(params.iter()), |_| {
                        Ok(())
                    })
                    .optional()?
                    .is_some()
                {
                    continue;
                }
                // this node's own columns survive the replace
                let keep: Vec<(&str, rusqlite::types::Value)> =
                    match obj.get("id").and_then(|v| v.as_str()) {
                        Some(id) => NODE_LOCAL_COLUMNS
                            .iter()
                            .filter(|(t, _)| *t == table.as_str())
                            .flat_map(|(_, cols)| cols.iter())
                            .filter_map(|c| {
                                tx.query_row(
                                    &format!("SELECT {c} FROM {table} WHERE id = ?1"),
                                    [id],
                                    |r| r.get::<_, rusqlite::types::Value>(0),
                                )
                                .optional()
                                .ok()
                                .flatten()
                                .map(|v| (*c, v))
                            })
                            .collect(),
                        None => vec![],
                    };
                // A note's words come with its row. Where they can't be had now
                // the row waits for the next sync, or the old words here would
                // pass for this version's for good. Only a move into the vault
                // doesn't wait.
                if table == "notes_index" {
                    let said = |c: &str| obj.get(c).and_then(|v| v.as_str()).unwrap_or("");
                    if let Err(why) = take_words(state, &notes_dir, said("path")) {
                        tracing::warn!("a note from another node waits for its words: {why}");
                        if said("scope") == "private" {
                            let away = "UPDATE notes_index SET scope = 'private' WHERE id = ?1";
                            tx.execute(away, [said("id")])?;
                        }
                        continue;
                    }
                }
                tx.execute(&sql, rusqlite::params_from_iter(params))?;
                // a board whose entries (or row) changed: its search index
                // is written again once its file is here (below)
                match table.as_str() {
                    "board_entries" => {
                        if let Some(board) = obj.get("board_id").and_then(|v| v.as_str()) {
                            boards.insert(board.to_string());
                        }
                    }
                    "notes_index"
                        if obj.get("kind").and_then(|v| v.as_str())
                            == Some(super::coordination::BOARD_KIND) =>
                    {
                        if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                            boards.insert(id.to_string());
                        }
                    }
                    _ => {}
                }
                if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                    if table == "notes_index" {
                        notes.push(id.to_string());
                    }
                    for (c, v) in keep {
                        tx.execute(
                            &format!("UPDATE {table} SET {c} = ?1 WHERE id = ?2"),
                            rusqlite::params![v, id],
                        )?;
                    }
                }
                applied += 1;
            }
        }
        // relationships: resolve entity by (name, type), create Person/Org
        // shells when missing (episodes usually carried them already)
        if let Some(rels) = state
            .get("relationships_by_name")
            .and_then(|v| v.as_array())
        {
            // Multi-master merge (NOT replace-all — the 2026-07-27 fix): the
            // old `DELETE FROM relationships` here wiped any relationship the
            // receiver had that the sender lacked. We now merge per logical
            // key (entity + kind + t_valid) under LWW, so receiver-only
            // relationships survive. Relationship ids are per-node random, so
            // the key can't be the id.
            for r in rels {
                let (Some(name), Some(etype), Some(id), Some(kind), Some(origin), Some(status)) = (
                    r.get("name").and_then(|v| v.as_str()),
                    r.get("type").and_then(|v| v.as_str()),
                    r.get("id").and_then(|v| v.as_str()),
                    r.get("kind").and_then(|v| v.as_str()),
                    r.get("origin").and_then(|v| v.as_str()),
                    r.get("status").and_then(|v| v.as_str()),
                ) else {
                    continue;
                };
                let entity_id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM entities WHERE name = ?1 AND type = ?2
                         AND merged_into IS NULL LIMIT 1",
                        [name, etype],
                        |row| row.get(0),
                    )
                    .optional()?;
                let entity_id = match entity_id {
                    Some(id) => id,
                    None => {
                        let new_id = crate::ids::entity_id();
                        tx.execute(
                            "INSERT INTO entities (id, type, name, scope, created_at)
                             VALUES (?1, ?2, ?3, 'personal', ?4)",
                            rusqlite::params![new_id, etype, name, now_utc()],
                        )?;
                        new_id
                    }
                };
                // created_at/updated_at are NOT NULL in the schema —
                // carry the sender's stamps, fall back to now for an
                // older sender that didn't export them (this omission
                // 500'd every mirror cycle before the progress surface
                // exposed it, 2026-07-13).
                let now = now_utc();
                // LWW per logical key: keep our copy if it is strictly newer,
                // else replace exactly that (entity,kind,t_valid) relationship.
                let tvalid = r.get("t_valid").and_then(|v| v.as_str());
                let sender_ts = r.get("updated_at").and_then(|v| v.as_str()).unwrap_or(&now);
                let local_ts: Option<String> = tx
                    .query_row(
                        "SELECT updated_at FROM relationships
                         WHERE entity_id=?1 AND kind=?2 AND IFNULL(t_valid,'')=IFNULL(?3,'')
                         ORDER BY updated_at DESC LIMIT 1",
                        rusqlite::params![entity_id, kind, tvalid],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(local) = &local_ts {
                    if local.as_str() > sender_ts {
                        continue; // our relationship is newer — keep it
                    }
                }
                // Already exactly this (ids are per node, so not compared):
                // no rewrite, not counted (the 0.5.68 sync-loop fix).
                let same = tx
                    .query_row(
                        "SELECT 1 FROM relationships
                         WHERE entity_id=?1 AND kind=?2 AND IFNULL(t_valid,'')=IFNULL(?3,'')
                           AND origin IS ?4 AND status IS ?5 AND note IS ?6
                           AND t_invalid IS ?7 AND updated_at IS ?8 LIMIT 1",
                        rusqlite::params![
                            entity_id,
                            kind,
                            tvalid,
                            origin,
                            status,
                            r.get("note").and_then(|v| v.as_str()),
                            r.get("t_invalid").and_then(|v| v.as_str()),
                            sender_ts
                        ],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                if same {
                    continue;
                }
                tx.execute(
                    "DELETE FROM relationships
                     WHERE entity_id=?1 AND kind=?2 AND IFNULL(t_valid,'')=IFNULL(?3,'')",
                    rusqlite::params![entity_id, kind, tvalid],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO relationships
                     (id, entity_id, kind, origin, status, note, t_valid, t_invalid,
                      created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    rusqlite::params![
                        id,
                        entity_id,
                        kind,
                        origin,
                        status,
                        r.get("note").and_then(|v| v.as_str()),
                        r.get("t_valid").and_then(|v| v.as_str()),
                        r.get("t_invalid").and_then(|v| v.as_str()),
                        r.get("created_at").and_then(|v| v.as_str()).unwrap_or(&now),
                        r.get("updated_at").and_then(|v| v.as_str()).unwrap_or(&now),
                    ],
                )?;
                applied += 1;
            }
        }
        // Replay the rename trail (v37, item 14) against THIS node's
        // entities. Oldest first so chains (A→B→C) land in order; a
        // rename whose from_name no longer exists (already replayed, or
        // this node never minted the entity) is a no-op; a taken
        // to_name is left alone — merge review handles real collisions.
        {
            let renames: Vec<(String, String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT entity_type, from_name, to_name FROM entity_renames ORDER BY at, id",
                )?;
                let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                rows.collect::<std::result::Result<_, _>>()?
            };
            for (etype, from, to) in renames {
                tx.execute(
                    "UPDATE entities SET name = ?3
                     WHERE merged_into IS NULL AND type = ?1 AND name = ?2
                       AND NOT EXISTS (
                           SELECT 1 FROM entities
                           WHERE merged_into IS NULL AND type = ?1
                             AND lower(name) = lower(?3))",
                    rusqlite::params![etype, from, to],
                )?;
            }
        }
        // The sender sends every file it can read, those of notes that are
        // newer here too: one taken without its row would put the old words
        // back. Only one that is missing here is, for a note this node has (one
        // deleted for good here stays away); what can't be written now is
        // tried again by the next sync.
        let files = state.get("note_files").and_then(|v| v.as_object());
        for name in files.into_iter().flat_map(|files| files.keys()) {
            let path = format!("notes/{name}");
            let Some((file, Some(body))) = sent_words(state, &notes_dir, &path) else {
                continue;
            };
            let known = "SELECT EXISTS (SELECT 1 FROM notes_index WHERE path = ?1)";
            if !file.exists() && tx.query_row(known, [&path], |r| r.get::<_, bool>(0))? {
                write_whole(&file, body).ok();
            }
        }
        let ids: Vec<&str> = (notes.iter().map(String::as_str))
            .filter(|id| !boards.contains(*id))
            .collect();
        super::notes::reindex_notes(&tx, home, &ids)?;
        tx.commit()?;
        drop(conn);
        // v79: a board's search index holds its live entries, each with its
        // writer (coordination.rs `board_index_body`) — written again for
        // every board the mirror changed
        if !boards.is_empty() {
            let conn = self.lock();
            for board in &boards {
                super::coordination::reindex_board(&conn, home, board)?;
            }
        }
        Ok(applied)
    }

    /// One page of the operational-journal feed (v43 Phase 3): entries
    /// after `after` (an op_journal.seq cursor), oldest first. Entries
    /// received FROM a peer never re-export (actor `peer:%` — the
    /// episodes echo guard, same rule), so a two-node pairing converges
    /// with zero ping-pong. Post-images ship verbatim (peers are full
    /// replicas — the friend surface never sees this endpoint).
    /// `requester` (multi-node M5): when a HUB serves a spoke, it
    /// relays entries it received from OTHER nodes and skips only the
    /// ones that came from the asking node (`peer:<its key name>`).
    /// None — a spoke pushing to its one hub — skips every received entry.
    pub fn journal_export(&self, after: i64, limit: usize) -> Result<serde_json::Value> {
        self.journal_export_for(after, limit, None)
    }

    pub fn journal_export_for(
        &self,
        after: i64,
        limit: usize,
        requester: Option<&str>,
    ) -> Result<serde_json::Value> {
        let conn = self.lock();
        let echo_guard = match requester {
            Some(_) => "actor != ?3",
            None => "actor NOT LIKE 'peer:%'",
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT seq, entry_id, entity_kind, entity_id, op, post_image, actor, ts
             FROM op_journal WHERE seq > ?1 AND {echo_guard}
             ORDER BY seq LIMIT ?2"
        ))?;
        let requester_actor = requester.map(|r| format!("peer:{r}")).unwrap_or_default();
        let map_row = |row: &rusqlite::Row| {
            Ok((
                row.get::<_, i64>(0)?,
                json!({
                    "entry_id": row.get::<_, String>(1)?,
                    "entity_kind": row.get::<_, String>(2)?,
                    "entity_id": row.get::<_, String>(3)?,
                    "op": row.get::<_, String>(4)?,
                    "post_image": row.get::<_, Option<String>>(5)?,
                    "actor": row.get::<_, String>(6)?,
                    "ts": row.get::<_, String>(7)?,
                }),
            ))
        };
        let rows: Vec<rusqlite::Result<(i64, serde_json::Value)>> = if requester.is_some() {
            stmt.query_map(
                rusqlite::params![after, limit as i64, requester_actor],
                map_row,
            )?
            .collect()
        } else {
            stmt.query_map(rusqlite::params![after, limit as i64], map_row)?
                .collect()
        };
        let mut next = after;
        let mut entries = Vec::new();
        for row in rows {
            let (seq, entry) = row?;
            next = seq;
            entries.push(entry);
        }
        Ok(json!({
            "drained": entries.is_empty(),
            "entries": entries,
            "next": next,
        }))
    }

    /// Apply a peer's journal page: idempotent replay keyed by
    /// `entry_id` (INSERT OR IGNORE — a known entry is a no-op), actor
    /// rewritten to `peer:<name>` on the receiving node (the episodes
    /// precedent; also what keeps the entry out of our own export).
    ///
    /// A `delete` entry is THE one sync leg that removes rows across
    /// nodes, so it is LWW-gated: the row goes only when the tombstone
    /// is at-or-after the local row's stamp (ties → the delete wins —
    /// same-second create+purge must still propagate; the content stays
    /// restorable from the journal). A newer local edit survives an
    /// older tombstone, and the next mirror cycle re-seeds the sender.
    pub fn apply_journal(&self, actor: &Actor, batch: &serde_json::Value) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut applied = 0usize;
        for entry in batch
            .get("entries")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(entry_id), Some(kind), Some(id), Some(op), Some(ts)) = (
                entry.get("entry_id").and_then(|v| v.as_str()),
                entry.get("entity_kind").and_then(|v| v.as_str()),
                entry.get("entity_id").and_then(|v| v.as_str()),
                entry.get("op").and_then(|v| v.as_str()),
                entry.get("ts").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO op_journal
                     (entry_id, entity_kind, entity_id, op, post_image, actor, ts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    entry_id,
                    kind,
                    id,
                    op,
                    entry.get("post_image").and_then(|v| v.as_str()),
                    actor.actor,
                    ts
                ],
            )?;
            if inserted == 0 {
                continue; // already replayed — idempotent
            }
            applied += 1;
            if op == "delete" {
                if let Some((table, ts_expr)) = journaled_kind(kind) {
                    // one an agent made was ended when it was deleted, so an
                    // open copy here goes too, whatever its stamp
                    let ts = if table == "agent_todos" { "9999" } else { ts };
                    let removed = tx.execute(
                        &format!("DELETE FROM {table} WHERE id = ?1 AND {ts_expr} <= ?2"),
                        rusqlite::params![id, ts],
                    )?;
                    if removed > 0 {
                        // same side-index cleanup the local purge paths do
                        match table {
                            "tasks" => {
                                tx.execute("DELETE FROM task_mentions WHERE task_id = ?1", [id])?;
                            }
                            "intents" => {
                                tx.execute(
                                    "DELETE FROM intent_matches WHERE intent_id = ?1",
                                    [id],
                                )?;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    /// The highest episodes.rowid — "caught up" means watermark == this.
    pub fn sync_head(&self) -> Result<i64> {
        let conn = self.lock();
        conn.query_row("SELECT COALESCE(MAX(rowid), 0) FROM episodes /* all-episodes: peer sync carries every episode; a retirement travels as its own event */", [], |row| {
            row.get(0)
        })
        .map_err(Into::into)
    }

    /// The highest rowid this node will ever EXPORT — peer-received
    /// rows never re-export (the echo guard in `sync_export`), so the
    /// honest denominator for push progress excludes them. On a node
    /// whose newest rows arrived FROM the peer, `sync_head` overstates
    /// the total and the bar would never reach 100%.
    pub fn sync_export_head(&self) -> Result<i64> {
        let conn = self.lock();
        conn.query_row(
            "SELECT COALESCE(MAX(rowid), 0) FROM episodes WHERE actor NOT LIKE 'peer:%' /* all-episodes: peer sync carries every episode; a retirement travels as its own event */",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }

    /// (done, total) for the scope-change exchange relative to the push
    /// watermark `since` (an RFC3339 stamp): total = every episode whose
    /// scope was ever corrected (only those carry a stamp), done = the
    /// ones at or before the watermark, i.e. already offered to the
    /// peer. The empty watermark (never synced) counts zero done.
    pub fn scope_change_counts(&self, since: &str) -> Result<(i64, i64)> {
        let conn = self.lock();
        conn.query_row(
            "SELECT COALESCE(SUM(scope_changed_at <= ?1), 0), COUNT(*)
             FROM episodes WHERE scope_changed_at IS NOT NULL /* all-episodes: peer sync carries every episode; a retirement travels as its own event */",
            [since],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(Into::into)
    }

    /// Item count of the operational mirror: rows across the mirrored
    /// tables + relationships + note file bodies. The mirror is a
    /// replace-all snapshot per cycle, so progress is all-or-nothing —
    /// this is its weight in the combined replication percentage.
    pub fn operational_count(&self, home: &Home) -> Result<i64> {
        let mut total = 0i64;
        {
            let conn = self.lock();
            for table in OPERATIONAL_TABLES {
                total += conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })?;
            }
            total += conn.query_row("SELECT COUNT(*) FROM relationships", [], |row| {
                row.get::<_, i64>(0)
            })?;
        }
        if let Ok(entries) = std::fs::read_dir(home.root().join("notes")) {
            total += entries
                .flatten()
                .filter(|e| e.path().extension().map(|x| x == "md").unwrap_or(false))
                .count() as i64;
        }
        Ok(total)
    }

    /// Register (or update) THE peer — v1 is a single always-on
    /// counterpart. Reuses the sources registry (kind='peer', no schema
    /// change); the bearer key lives in ~/.hearthloom/.env, never here.
    pub fn set_peer(&self, actor: &Actor, name: &str, url: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM sources WHERE kind = 'peer'", [])?;
        conn.execute(
            "INSERT INTO sources (name, kind, adapter, config, capabilities, first_seen)
             VALUES (?1, 'peer', 'peer', ?2, '[]', ?3)",
            rusqlite::params![
                name,
                json!({"url": url.trim_end_matches('/')}).to_string(),
                crate::time::now_utc(),
            ],
        )?;
        super::record_mutation(
            &conn,
            actor,
            "peer_paired",
            &format!("peer_paired:{name}"),
            &json!({"name": name, "url": url}),
        )?;
        Ok(())
    }

    /// The configured peer, if any: (name, url).
    pub fn peer(&self) -> Result<Option<(String, String)>> {
        let conn = self.lock();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT name, config FROM sources WHERE kind = 'peer' LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(name, config)| {
            serde_json::from_str::<serde_json::Value>(&config)
                .ok()
                .and_then(|c| c.get("url").and_then(|u| u.as_str()).map(String::from))
                .map(|url| (name, url))
        }))
    }

    pub fn remove_peer(&self, actor: &Actor) -> Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM sources WHERE kind = 'peer'", [])?;
        // Reset every peer watermark: a future re-pair must re-offer
        // everything (stale cursors against a FRESH node silently pushed
        // nothing — 2026-07-18). Idempotent against a duplicate node. What
        // the old peer said about itself goes too.
        forget_peer_cursors(&conn)?;
        conn.execute(
            "DELETE FROM consolidation_state WHERE key = 'peer_inbound'",
            [],
        )?;
        super::record_mutation(&conn, actor, "peer_unpaired", "peer_unpaired", &json!({}))?;
        Ok(())
    }

    /// Forget every peer cursor (`PEER_CURSOR_KEYS`): the next exchange
    /// offers and asks for everything from the start — a new pairing
    /// (daemon `reset_cursors_for_new_peer`) as an unpairing does.
    pub fn reset_peer_cursors(&self) -> Result<()> {
        forget_peer_cursors(&self.lock())
    }
}

/// EVERY CURSOR A FRESH PEER NEEDS FROM THE START — each sync leg's push and
/// pull watermark (the daemon's `sync.rs`, `bus.rs`), and the progress kept
/// of the exchange with the peer before. Unpairing (`remove_peer`) and a new
/// pairing (`reset_peer_cursors`) both forget exactly these: a cursor left
/// behind keeps everything older than it from a fresh node — the agents leg
/// (stops, clearances, charters, tasks) as much as the episodes. A new leg
/// adds its cursors here; a daemon test fails on a leg's cursor missing.
pub const PEER_CURSOR_KEYS: &[&str] = &[
    "peer_push_cursor",
    "peer_pull_cursor",
    "peer_scope_push_ts",
    "peer_scope_pull_ts",
    "peer_mirror_ts",
    "peer_journal_push_seq",
    "peer_journal_pull_seq",
    "peer_photo_push_seq",
    "peer_photo_pull_seq",
    "peer_agents_push_ts",
    "peer_agents_pull_ts",
    "peer_retire_push_ts",
    "peer_retire_pull_ts",
    "peer_repair_push_ts",
    "peer_repair_pull_ts",
    "peer_sharing_push_ts",
    "peer_sharing_pull_ts",
    "peer_sharing_groups_sig",
    "peer_telemetry_push_ts",
    "peer_telemetry_pull_ts",
    "peer_llm_usage_push_ts",
    "peer_llm_usage_pull_ts",
    "peer_locations_push_ts",
    "peer_locations_pull_ts",
    "peer_contacts_push_ts",
    "peer_contacts_pull_ts",
    "peer_device_state_push_ts",
    "peer_device_state_pull_ts",
    "peer_movements_push_ts",
    "peer_movements_pull_ts",
    "peer_vehicles_push_ts",
    "peer_vehicles_pull_ts",
    "peer_mail_matches_push_ts",
    "peer_mail_matches_pull_ts",
    "peer_messages_push_ts",
    "peer_messages_pull_ts",
    "peer_agent_log_push_ts",
    "peer_agent_log_pull_ts",
    "peer_channels_push_ts",
    "peer_channels_pull_ts",
    "peer_notif_push_ts",
    "peer_notif_pull_ts",
    "peer_verdict_push_ts",
    "peer_verdict_pull_ts",
    "peer_plugin_kv_push_ts",
    "peer_plugin_kv_pull_ts",
    "peer_bus_cursor",
    "peer_first_sync_notified",
    "peer_fail_streak",
];

/// Where the note at `path` has its file here, and the words a sync brought
/// for it, if it did. None when it brought no files, or `path` isn't one.
fn sent_words<'a>(
    state: &'a serde_json::Value,
    dir: &Path,
    path: &str,
) -> Option<(PathBuf, Option<&'a str>)> {
    let files = state.get("note_files")?.as_object()?;
    let name = path
        .strip_prefix("notes/")
        .filter(|name| !name.contains('/') && !name.contains(".."))?;
    Some((dir.join(name), files.get(name).and_then(|v| v.as_str())))
}

/// Write what a sync brought for the note at `path`. An error when its words
/// can't be had now: they can't be written, or the sender couldn't read them
/// and older ones lie here.
fn take_words(state: &serde_json::Value, dir: &Path, path: &str) -> Result<()> {
    match sent_words(state, dir, path) {
        Some((file, Some(body))) => write_whole(&file, body)?,
        Some((file, None)) if file.exists() => anyhow::bail!("the other node didn't send them"),
        _ => {}
    }
    Ok(())
}

/// Write a file whole or not at all: beside it first (not as a `.md`, which
/// would be sent on), then in its place.
fn write_whole(file: &Path, body: &str) -> std::io::Result<()> {
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let beside = file.with_extension("md.arriving");
    std::fs::write(&beside, body)
        .and_then(|()| std::fs::rename(&beside, &file))
        .inspect_err(|_| {
            std::fs::remove_file(&beside).ok();
        })
}

fn forget_peer_cursors(conn: &rusqlite::Connection) -> Result<()> {
    for key in PEER_CURSOR_KEYS {
        conn.execute("DELETE FROM consolidation_state WHERE key = ?1", [key])?;
    }
    Ok(())
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::IngestBatch;

    fn draft(source_ref: &str, title: &str, scope: &str) -> EpisodeDraft {
        EpisodeDraft {
            source: "test".into(),
            source_ref: source_ref.into(),
            kind: "note".into(),
            title: title.into(),
            body: format!("body of {title}"),
            event_time: EventTime::parse_rfc3339("2026-07-01T10:00:00Z", TimeUncertainty::Exact)
                .unwrap(),
            trust: "self".into(),
            scope: Some(scope.into()),
            entities: vec![EntityRef {
                entity_type: "Person".into(),
                name: "Ada".into(),
                attributes: vec![],
                role: "mentioned".into(),
            }],
            edges: vec![],
        }
    }

    fn seeded() -> (Store, Home, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path().to_path_buf());
        home.init().unwrap();
        let store = Store::open(&home.db_path()).unwrap();
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "human:test".into(),
                    session_id: None,
                    episodes: vec![
                        draft("a", "public one", "personal"),
                        draft("b", "the secret", "private"),
                        draft("c", "public two", "work"),
                    ],
                },
            )
            .unwrap();
        (store, home, tmp)
    }

    #[test]
    fn test_export_is_full_replica_and_pages() {
        let (store, home, _tmp) = seeded();
        // A user's OWN peers replicate everything, private included
        // (2026-07-11 reversal) — the friend surface is where private
        // can never go.
        let page = store.sync_export(&home, 0, 10).unwrap();
        assert_eq!(page.episodes.len(), 3);
        assert!(page.episodes.iter().any(|e| e.title == "the secret"));
        assert!(page.episodes[0].body.contains("body of"));
        assert_eq!(page.episodes[0].entities[0].name, "Ada");
        // paging: ask again from the cursor → drained
        let more = store.sync_export(&home, page.next_cursor, 10).unwrap();
        assert!(more.drained);
    }

    #[test]
    fn test_roundtrip_is_idempotent() {
        let (store, home, _tmp) = seeded();
        let (peer_store, peer_home, _tmp2) = {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::at(tmp.path().to_path_buf());
            home.init().unwrap();
            (Store::open(&home.db_path()).unwrap(), home, tmp)
        };
        let page = store.sync_export(&home, 0, 10).unwrap();
        let batch = IngestBatch {
            actor: "peer:test".into(),
            session_id: None,
            episodes: page.episodes,
        };
        let first = peer_store.apply_batch(&peer_home, &batch).unwrap();
        assert_eq!(first.episodes_new, 3); // full replica: private included
                                           // peer-received rows never re-export — echo traffic is zero
        let echo = peer_store.sync_export(&peer_home, 0, 10).unwrap();
        assert!(echo.drained);
        // and even a forced re-apply of the same batch is a pure no-op
        let back = store.apply_batch(&home, &batch).unwrap();
        assert_eq!(back.episodes_new, 0);
        assert_eq!(back.episodes_existing, 3);
    }

    /// A hub relays one spoke's episodes to the other, and never hands a
    /// spoke back its own (the third-node bug: before 0.5.74 a hub
    /// re-exported nothing a peer had sent).
    #[test]
    fn test_hub_relays_one_spokes_episodes_to_another() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path().to_path_buf());
        home.init().unwrap();
        let hub = Store::open(&home.db_path()).unwrap();
        let draft = |r: &str| EpisodeDraft {
            source: "note".into(),
            source_ref: r.into(),
            kind: "note".into(),
            title: r.into(),
            body: format!("body of {r}"),
            event_time: crate::EventTime::unknown(),
            trust: "self".into(),
            scope: Some("personal".into()),
            entities: vec![],
            edges: vec![],
        };
        for (actor, r) in [
            ("peer:laptop", "from-laptop"),
            ("peer:mini", "from-mini"),
            ("human:hub", "on-hub"),
        ] {
            hub.apply_batch(
                &home,
                &IngestBatch {
                    actor: actor.into(),
                    session_id: None,
                    episodes: vec![draft(r)],
                },
            )
            .unwrap();
        }
        let refs = |page: SyncPage| -> Vec<String> {
            let mut v: Vec<String> = page.episodes.into_iter().map(|d| d.source_ref).collect();
            v.sort();
            v
        };
        assert_eq!(
            refs(hub.sync_export_for(&home, 0, 10, Some("mini")).unwrap()),
            ["from-laptop", "on-hub"]
        );
        assert_eq!(
            refs(hub.sync_export_for(&home, 0, 10, Some("laptop")).unwrap()),
            ["from-mini", "on-hub"]
        );
        // pushing upstream (no requester) still sends only this node's own
        assert_eq!(refs(hub.sync_export(&home, 0, 10).unwrap()), ["on-hub"]);
    }

    #[test]
    fn test_scope_lww_exchange() {
        let (store, home, _tmp) = seeded();
        let (peer, peer_home, _tmp2) = {
            let t = tempfile::tempdir().unwrap();
            let h = Home::at(t.path().to_path_buf());
            h.init().unwrap();
            (Store::open(&h.db_path()).unwrap(), h, t)
        };
        let page = store.sync_export(&home, 0, 10).unwrap();
        peer.apply_batch(
            &peer_home,
            &crate::ingest::IngestBatch {
                actor: "peer:t".into(),
                session_id: None,
                episodes: page.episodes,
            },
        )
        .unwrap();
        // relabel on origin → change flows to peer
        let ep = {
            let conn = store.lock();
            conn.query_row("SELECT id FROM episodes WHERE scope='work'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        store
            .apply_scope_classification(&Actor::new("human:t"), &ep, Some("family"))
            .unwrap();
        let changes = store.scope_changes_since("").unwrap();
        assert_eq!(changes.len(), 1);
        let applied = peer
            .apply_scope_changes(&Actor::new("peer:t"), &changes)
            .unwrap();
        assert_eq!(applied, 1);
        // replaying is a no-op (LWW strictness)
        assert_eq!(
            peer.apply_scope_changes(&Actor::new("peer:t"), &changes)
                .unwrap(),
            0
        );
    }

    #[test]
    fn test_sync_export_head_excludes_peer_rows() {
        let (store, home, _tmp) = seeded();
        assert_eq!(
            store.sync_export_head().unwrap(),
            store.sync_head().unwrap()
        );
        // a row received FROM a peer raises sync_head but not the
        // export head — it will never be pushed back out.
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "peer:cloud".into(),
                    session_id: None,
                    episodes: vec![draft("d", "from the peer", "personal")],
                },
            )
            .unwrap();
        assert_eq!(
            store.sync_head().unwrap(),
            store.sync_export_head().unwrap() + 1
        );
        // and the export cursor drains exactly at the export head
        let page = store.sync_export(&home, 0, 10).unwrap();
        assert_eq!(page.next_cursor, store.sync_export_head().unwrap());
    }

    #[test]
    fn test_scope_change_counts_track_watermark() {
        let (store, _home, _tmp) = seeded();
        // nothing ever relabeled → an empty category
        assert_eq!(store.scope_change_counts("").unwrap(), (0, 0));
        let ep = {
            let conn = store.lock();
            conn.query_row("SELECT id FROM episodes WHERE scope='work'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        store
            .apply_scope_classification(&Actor::new("human:t"), &ep, Some("family"))
            .unwrap();
        // stamped but not yet offered (empty watermark)
        assert_eq!(store.scope_change_counts("").unwrap(), (0, 1));
        // after the push watermark advances to the stamp → done
        let ts = store.scope_changes_since("").unwrap()[0].2.clone();
        assert_eq!(store.scope_change_counts(&ts).unwrap(), (1, 1));
    }

    #[test]
    fn test_operational_count_matches_the_mirror() {
        let (store, home, _tmp) = seeded();
        let base = store.operational_count(&home).unwrap();
        store
            .add_task(
                &Actor::new("human:t"),
                "plain",
                "water the garden",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        std::fs::create_dir_all(home.root().join("notes")).unwrap();
        std::fs::write(home.root().join("notes/test.md"), "# hi").unwrap();
        assert_eq!(store.operational_count(&home).unwrap(), base + 2);
    }

    #[test]
    fn test_operational_mirror_roundtrip_includes_relationships() {
        // The mirror must APPLY, not just export — a NOT NULL column
        // missing from the relationships insert 500'd every live cycle
        // until 2026-07-13. Roundtrip the whole payload.
        let (store, home, _tmp) = seeded();
        let actor = Actor::new("human:t");
        let ada: String = {
            let conn = store.lock();
            conn.query_row("SELECT id FROM entities WHERE name='Ada'", [], |r| r.get(0))
                .unwrap()
        };
        store
            .add_relationship(
                &actor,
                &ada,
                "friend",
                "declared",
                &[],
                Some("met at work"),
                None,
            )
            .unwrap();
        store
            .add_task(
                &actor,
                "plain",
                "call Ada",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        let exported = store.export_operational(&home).unwrap();
        let (peer, peer_home, _tmp2) = {
            let t = tempfile::tempdir().unwrap();
            let h = Home::at(t.path().to_path_buf());
            h.init().unwrap();
            (Store::open(&h.db_path()).unwrap(), h, t)
        };
        let applied = peer.apply_operational(&peer_home, &exported).unwrap();
        assert!(
            applied >= 2,
            "task + relationship should apply, got {applied}"
        );
        // The same payload again changes nothing — and must SAY nothing
        // changed: a non-zero count touches the bus and schedules another
        // sync (0.5.68 looped every ~10s on 2,953 "applied" rows).
        assert_eq!(peer.apply_operational(&peer_home, &exported).unwrap(), 0);
        // …and the sender re-applying its own state back is also a no-op.
        assert_eq!(
            store
                .apply_operational(&home, &peer.export_operational(&peer_home).unwrap())
                .unwrap(),
            0
        );
        let (kind, created): (String, String) = {
            let conn = peer.lock();
            conn.query_row(
                "SELECT kind, created_at FROM relationships LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(kind, "friend");
        assert!(!created.is_empty());
    }

    /// Every note file of the sender comes with every sync, those of notes
    /// that are older there too: they never take back what was written here.
    #[test]
    fn test_a_note_file_arrives_only_with_its_newer_row() {
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let send = |from: &Store, from_home: &Home, to: &Store, to_home: &Home| {
            to.apply_operational(to_home, &from.export_operational(from_home).unwrap())
                .unwrap()
        };
        let id = a
            .create_note(&actor, &a_home, "Plan", "first", &[], "personal", None)
            .unwrap();
        send(&a, &a_home, &b, &b_home);
        let text = |s: &Store, home: &Home| s.note_uncounted(home, &id).unwrap().unwrap().1;
        assert_eq!(text(&b, &b_home), "first");

        b.update_note(&actor, &b_home, &id, None, Some("second"), None, None, 1)
            .unwrap();
        b.lock()
            .execute(
                "UPDATE notes_index SET updated_at = '2099-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        assert_eq!(send(&a, &a_home, &b, &b_home), 0);
        assert_eq!(text(&b, &b_home), "second", "the older file stayed out");
        send(&b, &b_home, &a, &a_home);
        assert_eq!(text(&a, &a_home), "second");

        // one that is missing here is taken, whatever its row says
        std::fs::remove_file(b_home.root().join("notes/plan.md")).unwrap();
        assert_eq!(send(&a, &a_home, &b, &b_home), 0);
        assert_eq!(text(&b, &b_home), "second");
    }

    /// Where a note's words can't be had its row waits, and nothing else does:
    /// the next sync brings both, where a newer row over older words would
    /// have been taken for settled. A move into the vault comes at once.
    #[test]
    fn test_a_note_waits_for_its_words() {
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let id = a
            .create_note(&actor, &a_home, "Plan", "first", &[], "personal", None)
            .unwrap();
        let send = || {
            b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
                .unwrap()
        };
        let stamp = |to: &str| {
            let sql = format!("UPDATE notes_index SET {to}");
            a.lock().execute(&sql, []).unwrap();
        };
        let held = || {
            let sql = "SELECT version, scope FROM notes_index WHERE id = ?1";
            b.lock()
                .query_row(sql, [&id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .unwrap()
        };
        let text = || b.note_uncounted(&b_home, &id).unwrap().unwrap().1;
        send();
        a.update_note(&actor, &a_home, &id, None, Some("second"), None, None, 1)
            .unwrap();
        stamp("updated_at = '2099-01-01T00:00:00Z'");
        a.add_intent(&actor, "garden", "garden retreat").unwrap();
        // a folder stands where the file goes: nobody can write that
        let file = b_home.root().join("notes/plan.md");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(send(), 1, "the goal came all the same");
        assert_eq!(held(), (1, "personal".into()));
        let left = std::fs::read_dir(b_home.root().join("notes")).unwrap();
        assert_eq!(left.count(), 1, "nothing half written is left");

        std::fs::remove_dir(&file).unwrap();
        assert_eq!(send(), 1);
        assert_eq!((held().0, text().as_str()), (2, "second"));
        assert_eq!(send(), 0);

        // words the sender couldn't read: what lies here isn't this version's
        let at_a = a_home.root().join("notes/plan.md");
        a.update_note(&actor, &a_home, &id, None, Some("third"), None, None, 2)
            .unwrap();
        stamp("updated_at = '2099-01-02T00:00:00Z', scope = 'private'");
        std::fs::remove_file(&at_a).unwrap();
        assert_eq!(send(), 0);
        assert_eq!(held(), (2, "private".into()), "it is put away all the same");
        std::fs::write(&at_a, "third").unwrap();
        assert_eq!(send(), 1);
        b.vault_unlock(5);
        assert_eq!((held().0, text().as_str()), (3, "third"));
    }

    /// A note from the other node is found, and leads on, as one written here.
    #[test]
    fn test_a_note_that_arrives_is_in_the_index() {
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let note = |title: &str, body: &str| {
            a.create_note(&actor, &a_home, title, body, &[], "personal", None)
                .unwrap()
        };
        let from = note("Boats", "Ask @[Ada] about the harbour, see [[Ropes]].");
        let to = note("Ropes", "Three of them.");
        let send = || {
            b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
                .unwrap()
        };
        send();
        let found = |word: &str| -> Vec<String> {
            let rows = b.list_notes(Some(word), 10).unwrap();
            rows.into_iter().map(|n| n.id).collect()
        };
        assert_eq!(found("harbour"), [from.as_str()]);
        assert_eq!(b.note_links(&from).unwrap()[0].0, to);
        let mentions = b.note_mention_entities(&from).unwrap();
        assert_eq!(mentions[0].1, "Ada");

        // an edit there takes its old words out of the index here
        a.update_note(&actor, &a_home, &from, None, Some("Sold."), None, None, 1)
            .unwrap();
        a.lock()
            .execute(
                "UPDATE notes_index SET updated_at = '2099-01-01T00:00:00Z' WHERE id = ?1",
                [&from],
            )
            .unwrap();
        send();
        assert!(found("harbour").is_empty());
        assert_eq!(found("sold"), [from.as_str()]);
        assert!(b.note_links(&from).unwrap().is_empty());
    }

    #[test]
    fn test_a_column_this_build_lacks_is_ignored() {
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        a.add_intent(&actor, "garden", "garden retreat").unwrap();
        let mut export = a.export_operational(&a_home).unwrap();
        export["intents"][0]["from_a_newer_build"] = serde_json::json!("x");
        assert_eq!(b.apply_operational(&b_home, &export).unwrap(), 1);
    }

    /// A node that held a task before it knew `handoff` sends it as unset
    /// once it is upgraded, under the same stamp: that takes nothing back.
    #[test]
    fn test_a_field_one_copy_never_knew_isnt_lost_to_a_tie() {
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let (owner, what) = (Actor::new("human:t"), "count the boats");
        let id = a
            .add_task(
                &owner,
                "plain",
                what,
                None,
                None,
                "one-time",
                "work",
                None,
                None,
                &[],
            )
            .unwrap();
        let handed = r#"{"to":"ag_1"}"#;
        a.lock()
            .execute(
                "UPDATE tasks SET handoff = ?2 WHERE id = ?1",
                rusqlite::params![id, handed],
            )
            .unwrap();
        let whole = a.export_operational(&a_home).unwrap();
        let mut old = whole.clone();
        old["tasks"][0]["handoff"] = serde_json::Value::Null;
        let held = |s: &Store| -> Option<String> {
            s.lock()
                .query_row("SELECT handoff FROM tasks WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        a.apply_operational(&a_home, &old).unwrap();
        assert_eq!(held(&a).as_deref(), Some(handed));
        // and the other takes the copy that has it
        b.apply_operational(&b_home, &old).unwrap();
        assert_eq!(held(&b), None);
        b.apply_operational(&b_home, &whole).unwrap();
        assert_eq!(held(&b).as_deref(), Some(handed));
    }

    #[test]
    fn test_node_local_columns_stay_put_and_ties_settle() {
        // 0.5.91, the "mirrored":3 loop: a goal's watch progress is each
        // node's own and changed without a newer stamp, so two spokes
        // traded their copies at the hub on every cycle.
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let id = a.add_intent(&actor, "garden", "garden retreat").unwrap();
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        let raw = |s: &Store, sql: &str| {
            s.lock().execute(sql, rusqlite::params![id]).unwrap();
        };
        raw(&a, "UPDATE intents SET last_seq = 900, last_checked = '2026-11-05T01:00:00Z' WHERE id = ?1");
        raw(
            &b,
            "UPDATE intents SET last_seq = 40, last_checked = '2026-11-05T02:00:00Z' WHERE id = ?1",
        );
        let export = a.export_operational(&a_home).unwrap();
        assert!(
            export["intents"][0].get("last_seq").is_none(),
            "a node's watch progress isn't sent"
        );
        assert_eq!(
            b.apply_operational(&b_home, &export).unwrap(),
            0,
            "nothing changed"
        );
        let seq: i64 = b
            .lock()
            .query_row("SELECT last_seq FROM intents WHERE id = ?1", [&id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(seq, 40, "B keeps its own progress");

        // an older peer that still sends it: ignored, and kept on replace
        let mut old = export.clone();
        old["intents"][0]["last_seq"] = serde_json::json!(900);
        old["intents"][0]["query"] = serde_json::json!("garden retreat 2026");
        old["intents"][0]["updated_at"] = serde_json::json!("2099-01-01T00:00:00Z");
        assert_eq!(b.apply_operational(&b_home, &old).unwrap(), 1);
        let (seq, query): (i64, String) = b
            .lock()
            .query_row(
                "SELECT last_seq, query FROM intents WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((seq, query.as_str()), (40, "garden retreat 2026"));

        // the same stamp, different contents: both directions agree on one
        raw(
            &a,
            "UPDATE intents SET query = 'alpha', updated_at = '2100-01-01T00:00:00Z' WHERE id = ?1",
        );
        raw(
            &b,
            "UPDATE intents SET query = 'omega', updated_at = '2100-01-01T00:00:00Z' WHERE id = ?1",
        );
        let from_a = a.export_operational(&a_home).unwrap();
        let from_b = b.export_operational(&b_home).unwrap();
        let took_a = b.apply_operational(&b_home, &from_a).unwrap();
        let took_b = a.apply_operational(&a_home, &from_b).unwrap();
        assert_eq!(took_a + took_b, 1, "exactly one side gives way");
        let q = |s: &Store| -> String {
            s.lock()
                .query_row("SELECT query FROM intents WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        assert_eq!(q(&a), q(&b), "and they agree");
        assert_eq!(
            b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
                .unwrap()
                + a.apply_operational(&a_home, &b.export_operational(&b_home).unwrap())
                    .unwrap(),
            0,
            "settled: the next cycle changes nothing"
        );
    }

    #[test]
    fn test_operational_merge_is_multimaster_lww() {
        // Regression for the 2026-07-27 task-loss incident: the operational
        // mirror used to DELETE FROM + replace-all, so a task created or
        // completed on one node was clobbered by the other's snapshot. The
        // merge must now (a) KEEP receiver-only rows (union, never delete),
        // (b) let a NEWER row win by updated_at, (c) let an OLDER row lose.
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let mk = |s: &Store, d: &str| {
            s.add_task(
                &actor,
                "plain",
                d,
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap()
        };
        // a shared row (same id on both, seeded by a first merge)
        let s = mk(&a, "shared");
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        // divergent local-only rows
        let za = mk(&a, "only-A");
        let zb = mk(&b, "only-B");
        // diverge the shared row: A's copy older, B's copy newer
        let raw = |s: &Store, id: &str, desc: &str, ts: &str| {
            let c = s.lock();
            c.execute(
                "UPDATE tasks SET description=?1, updated_at=?2 WHERE id=?3",
                rusqlite::params![desc, ts, id],
            )
            .unwrap();
        };
        raw(&a, &s, "from-A", "2026-06-01T00:00:00Z");
        raw(&b, &s, "from-B", "2026-12-01T00:00:00Z");
        let desc = |s: &Store, id: &str| -> String {
            let c = s.lock();
            c.query_row("SELECT description FROM tasks WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        // merge A -> B
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        assert_eq!(
            desc(&b, &zb),
            "only-B",
            "receiver-only task must survive the merge (union, no DELETE)"
        );
        assert_eq!(desc(&b, &za), "only-A", "sender-only task must arrive");
        assert_eq!(
            desc(&b, &s),
            "from-B",
            "newer local row must win LWW over an older sender row"
        );
        // reverse merge B -> A: A's older shared copy is superseded, A gains only-B
        a.apply_operational(&a_home, &b.export_operational(&b_home).unwrap())
            .unwrap();
        assert_eq!(desc(&a, &s), "from-B", "newer sender row must win LWW");
        assert_eq!(
            desc(&a, &zb),
            "only-B",
            "reverse merge brings the peer's task"
        );
        assert_eq!(
            desc(&a, &za),
            "only-A",
            "own task survives the reverse merge"
        );
    }

    #[test]
    fn test_merge_absent_local_row_applies() {
        // The LWW gate reads the local timestamp as an Option (the 2026-07-27
        // hotfix) so an absent row — or a legacy NULL ts — resolves to None
        // and the sender's row applies rather than erroring the mirror.
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let id = a
            .add_task(
                &actor,
                "plain",
                "x",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        {
            let c = b.lock();
            c.execute("DELETE FROM tasks WHERE id=?1", [&id]).unwrap();
        }
        {
            let c = a.lock();
            c.execute(
                "UPDATE tasks SET description='newer', updated_at='2030-01-01T00:00:00Z' WHERE id=?1",
                [&id],
            )
            .unwrap();
        }
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        let d: String = {
            let c = b.lock();
            c.query_row("SELECT description FROM tasks WHERE id=?1", [&id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(
            d, "newer",
            "sender row must apply when the local row is absent"
        );
    }

    #[test]
    fn test_task_journal_restore() {
        // A purged task (content and all) must be restorable from the
        // operational journal — the recovery path the incident lacked.
        let (s, _h, _t) = seeded();
        let actor = Actor::new("human:t");
        let payload = serde_json::json!({"items":[{"text":"socks","done":false},{"text":"tent","done":false}]});
        let id = s
            .add_task(
                &actor,
                "checklist",
                "packing list",
                Some(&payload),
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        s.update_task(&actor, &id, None, None, Some("archived"), None, None)
            .unwrap();
        s.purge_task(&actor, &id).unwrap();
        assert!(s.task(&id).unwrap().is_none(), "task should be purged");
        s.restore_task(&actor, &id).unwrap();
        let t = s.task(&id).unwrap().expect("task restored from journal");
        assert_eq!(t.description, "packing list");
        let items = t
            .payload
            .and_then(|p| p.get("items").and_then(|i| i.as_array()).map(|a| a.len()));
        assert_eq!(
            items,
            Some(2),
            "checklist items restored from the journal post-image"
        );
    }

    #[test]
    fn test_journal_sync_propagates_purge() {
        // Phase 3: a purge on node A must finally remove the row on node B
        // (before this, the operational merge was a pure union and purged
        // tasks lived forever on the other node). Replay is idempotent and
        // peer-received entries never re-export (echo guard).
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let id = a
            .add_task(
                &actor,
                "plain",
                "doomed",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        assert!(b.task(&id).unwrap().is_some(), "task mirrored to B");
        a.update_task(&actor, &id, None, None, Some("archived"), None, None)
            .unwrap();
        a.purge_task(&actor, &id).unwrap();
        let feed = a.journal_export(0, 500).unwrap();
        assert!(!feed["drained"].as_bool().unwrap());
        let peer = Actor::new("peer:a");
        let applied = b.apply_journal(&peer, &feed).unwrap();
        assert!(applied >= 1);
        assert!(
            b.task(&id).unwrap().is_none(),
            "purge on A must propagate to B"
        );
        // idempotent: replaying the same page changes nothing
        assert_eq!(b.apply_journal(&peer, &feed).unwrap(), 0);
        // echo guard: everything B holds journal-wise came from the peer,
        // so B's own export is empty — no ping-pong.
        assert!(b.journal_export(0, 500).unwrap()["drained"]
            .as_bool()
            .unwrap());
        // and the mirror can't resurrect it: B's copy predates the
        // tombstone, so applying B's snapshot on A leaves the row gone.
        a.apply_operational(&a_home, &b.export_operational(&b_home).unwrap())
            .unwrap();
        assert!(
            a.task(&id).unwrap().is_none(),
            "mirror must not resurrect a tombstoned row"
        );
    }

    #[test]
    fn test_newer_edit_survives_older_tombstone() {
        // The LWW guard on the one deleting leg: an edit on B stamped AFTER
        // A's purge must survive the tombstone — and the next mirror cycle
        // re-seeds A with the surviving row (multi-master, both directions).
        let (a, a_home, _ta) = seeded();
        let (b, b_home, _tb) = seeded();
        let actor = Actor::new("human:t");
        let id = a
            .add_task(
                &actor,
                "plain",
                "contested",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        b.apply_operational(&b_home, &a.export_operational(&a_home).unwrap())
            .unwrap();
        a.update_task(&actor, &id, None, None, Some("archived"), None, None)
            .unwrap();
        a.purge_task(&actor, &id).unwrap();
        {
            let c = b.lock();
            c.execute(
                "UPDATE tasks SET description='edited-later', updated_at='2030-01-01T00:00:00Z'
                 WHERE id=?1",
                [&id],
            )
            .unwrap();
        }
        b.apply_journal(&Actor::new("peer:a"), &a.journal_export(0, 500).unwrap())
            .unwrap();
        let survivor = b.task(&id).unwrap();
        assert_eq!(
            survivor.map(|t| t.description).as_deref(),
            Some("edited-later"),
            "a newer edit on B must survive A's older tombstone"
        );
        // B's snapshot re-seeds A: the sender copy is newer than A's
        // tombstone, so the resurrection gate lets it through.
        a.apply_operational(&a_home, &b.export_operational(&b_home).unwrap())
            .unwrap();
        assert!(
            a.task(&id).unwrap().is_some(),
            "newer surviving row must return to A"
        );
    }

    #[test]
    fn test_peer_registry_roundtrip() {
        let (store, _home, _tmp) = seeded();
        let actor = Actor::new("human:test");
        assert!(store.peer().unwrap().is_none());
        store
            .set_peer(&actor, "attic", "https://brain.example.com/")
            .unwrap();
        let (name, url) = store.peer().unwrap().unwrap();
        assert_eq!(name, "attic");
        assert_eq!(url, "https://brain.example.com"); // trailing slash trimmed
        store.remove_peer(&actor).unwrap();
        assert!(store.peer().unwrap().is_none());
    }

    /// Unpairing forgets the agent-messages leg's cursors too (v79): a
    /// fresh node paired next is offered every message from the start.
    #[test]
    fn test_unpairing_resets_the_messages_cursors() {
        let (store, _home, _tmp) = seeded();
        let actor = Actor::new("human:test");
        store
            .set_peer(&actor, "attic", "https://brain.example.com/")
            .unwrap();
        for key in ["peer_messages_push_ts", "peer_messages_pull_ts"] {
            store
                .set_consolidation_state(key, "2026-11-01T00:00:00.000Z")
                .unwrap();
        }
        store.remove_peer(&actor).unwrap();
        for key in ["peer_messages_push_ts", "peer_messages_pull_ts"] {
            assert_eq!(store.consolidation_state(key).unwrap(), None, "{key}");
        }
    }

    #[test]
    fn test_rename_trail_replays_on_the_receiver() {
        let actor = Actor::new("human:test".to_string());
        // Sender: mints a Project and renames it (v37 trail row).
        let (sender, sender_home, _t1) = seeded();
        sender.declare_project(&actor, "Orrery").unwrap();
        let proj = sender.entity_by_name("Orrery").unwrap().unwrap();
        sender
            .rename_entity(&actor, &proj.id, "Hearthloom")
            .unwrap();
        // Receiver: knows the entity under its OLD name, with a
        // DIFFERENT id (peers mint ids independently).
        let (receiver, receiver_home, _t2) = seeded();
        receiver.declare_project(&actor, "Orrery").unwrap();
        let state = sender.export_operational(&sender_home).unwrap();
        receiver.apply_operational(&receiver_home, &state).unwrap();
        // The replay renamed the receiver's own row instead of leaving
        // a stale "Orrery" to diverge from the sender.
        assert!(receiver.entity_by_name("Hearthloom").unwrap().is_some());
        assert!(receiver.entity_by_name("Orrery").unwrap().is_none());
        // Idempotent: applying the same mirror again changes nothing.
        receiver.apply_operational(&receiver_home, &state).unwrap();
        assert!(receiver.entity_by_name("Hearthloom").unwrap().is_some());
    }
}
