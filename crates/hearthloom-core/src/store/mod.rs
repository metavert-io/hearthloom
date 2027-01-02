//! The substrate store: one SQLite file, WAL mode, FTS5, migrations via
//! `PRAGMA user_version`.
//!
//! Only the daemon may construct a writable `Store` against the real
//! database file (design law #4). Every write records a row in the
//! append-only `mutations` log with actor identity and an idempotency
//! key; the change feed is a cursor over that log.

mod agent_log;
mod agent_work;
mod agents;
mod api_keys;
mod ask;
mod auth;
mod brain_fs;
mod browse;
mod cascades;
mod channels;
mod charters;
mod checks;
mod clearance;
mod compartments;
mod connections;
mod contacts;
mod coordination;
mod deadline;
mod device_state;
mod episodes;
mod export_all;
mod galaxy;
mod given_note;
mod graph;
mod groups;
mod growing;
mod guidance;
mod health;
mod ingest_apply;
mod ingest_log;
mod intents;
mod lint;
mod llm_usage;
mod locations;
pub mod mail;
pub mod mail_draft;
pub mod mail_watch;
mod movements;
mod network;
mod notes;
mod notifications;
mod oauth;
mod observations;
mod opportunities;
mod orders;
mod own_tasks;
mod owned;
mod photo;
mod plugins;
mod privacy;
mod projects;
mod provenance;
mod quarantine;
pub mod raw_sql;
mod recall;
mod relationships;
mod repair;
mod resolve;
mod retire;
mod search;
mod sees;
mod self_model;
mod sharing;
mod supervision;
mod sync;
mod task_note;
mod tasks;
mod telemetry;
#[cfg(test)]
mod trace;
mod vectors;
mod verdicts;

pub use agent_log::{
    ended_words, log_cutoff, report_body, says_done, AgentLogRow, AppReport, Comms, LogFilter,
    LogStanding, NewTell, COMMS_DETAIL, COMMS_MOMENTS, COMMS_NOTE_CHARS, LOG_KEEP_DAYS,
    LOG_MOMENTS, LOG_NOTE, NO_RESULT_WHY, REPORT_KEPT_FROM_AGENTS, TELLS_A_DAY, TELLS_A_RUN,
    TELL_CHARS,
};
pub use agent_work::{
    run_end, RunEnd, RunTodo, WorkCounts, WorkMark, WorkPage, WorkState, DECLINED_WHY,
};
pub use agents::{
    decide, decide_all, AgentIn, AgentRow, AgentTaskRow, Decision, NewAgentTask, Policy, TaskStart,
    ACTION_CLASSES, BRIDGE_KEY, CHAIN_CLAIMED, ENVELOPE_KEY, HARNESSES, MAX_BRIEF_LABELS,
    MOVES_OUT_KEY, PRESETS, PRESET_FETCH, TASK_BRIEF_CHARS,
};
pub use api_keys::{
    Access, ApiKeyClaims, ApiKeyRow, GrantVerdict, KeyGrants, API_KEY_SCOPES, REQUEST_WINDOW_SECS,
};
pub use ask::AskRecord;
pub use auth::SESSION_DAYS;
pub use brain_fs::{BrainFsHit, BrainFsItem};
pub use browse::{
    EdgeBrowseRow, EdgeFacets, EdgePage, EntityBrowseRow, EntityFacets, EntityPage, EpisodeFacets,
    EpisodeFilter, EpisodePage, FacetCount, IdentityBrowseRow, IdentityFacets, IdentityPage,
    SourceRow, VirtualSourceDef,
};
pub use cascades::{CascadeContext, CascadeSeed};
pub use channels::{
    AskTold, ChannelAsk, ChannelPlace, ChannelProblem, ChannelSenders, MessagingChannel, OutboxRow,
    QuietHours, Sent, Tells, CHANNEL_WAIT_HOURS, NOT_ITS,
};
pub use charters::{check_read_command, plain_command_words, read_command_match, Charter};
pub use checks::{merge_results, CheckResult, TaskChecks};
pub use clearance::{
    agent_id_shaped, board_check, board_shaped, flow_check, talk_shaped, Channel, Clearance,
    ContentLabel, MemoryLevel, ReadAccess, ResolvedClearance, WrittenUnder, AGENT_WORDS,
    BOARD_WORDS, LOG_WORDS, OWNER_WORDS, PACKAGE_WORDS, READ_IN_PLACE, TALK_OWNER,
};
pub use compartments::{
    check_compartments, enter_area_filter, enter_compartments, Compartment, CompartmentFilter,
    CompartmentGuard, COMPARTMENT_KINDS,
};
pub use connections::ConnectionUpsert;
pub use contacts::{ContactCardIn, PendingContact};
pub use coordination::{
    shown_title, trim_cutoff, BoardEntryRow, BoardRow, EntryPage, EntryView, MessageRow,
    NewBoardEntry, NewMessage, BOARD_KIND, BOARD_PAGE, ENTRY_CHARS, MESSAGE_CHARS,
    MESSAGE_KEEP_DAYS, OWNER_WRITER,
};
pub use deadline::{
    enter_query_deadline, interrupted_by_deadline, unless_out_of_time, QueryDeadline,
    DEADLINE_PASSED,
};
pub use device_state::DeviceStateIn;
pub use episodes::{printable_name, source_lines, EpisodeRow, PendingExtraction, SourceShare};
pub use export_all::{is_internal_table, TableClass, TABLE_CLASSES};
pub use given_note::{GivenStands, GIVEN_NOTE};
pub use graph::{
    ClaimOutcome, DossierEdge, EntityDossier, EntityRow, MergeRecord, ReviewItem, TraverseHop,
};
pub use groups::{FriendAccess, GroupRow, GROUP_PREFIX};
pub use growing::{
    chat_lines, chrome_day_holds, chrome_named_ref, growing_copy, growing_items, GrowingCopy,
    GROWING_SOURCES,
};
pub use guidance::{Guidance, NewGuidance, Told, GUIDANCE_ALL_CHARS, GUIDANCE_CHARS};
pub use health::{HealthSampleRow, StoredHealthSample};
pub use ingest_apply::{mail_sender, same_record, OWNER_ONLY_SOURCES};
pub use intents::{IntentMatch, IntentRow};
pub use lint::ReviewInputs;
pub use movements::{
    MovementIn, StoredMovement, VehicleProfile, ATTRIBUTION_MODES, MOVEMENT_MODES,
    SCOPES as MOVEMENT_SCOPES,
};
pub use network::{GrantRow, NetworkHit, GRANTABLE_SPHERES};
pub use notes::NoteConflict;
pub use notes::{note_prefill_for_task, parse_template, render_template, NoteRow, TemplateDef};
pub use notes::{
    owner_words_kind, NoteImport, NoteWriter, AGENT_ORIGIN, AGENT_RECIPE_KIND, NATIVE_ORIGIN,
    RECIPE_KIND,
};
pub use notifications::{validate_link, NotificationRow};
pub use oauth::{
    base64url, random_secret, redirect_allowed, redirect_registrable, IssuedTokens, OAuthClientRow,
    OAuthGrant, RefreshOutcome, ACCESS_TOKEN_SECS, OAUTH_CLIENT_KINDS, REFRESH_TOKEN_DAYS,
};
pub use observations::{ObservationIn, StoredObservation};
pub use opportunities::OpportunityRow;
pub use orders::{
    order_slot, order_task_id, parse_order_slot, OrderIn, OrderRow, OrderTask, CONSUMED_DAYS,
    ORDER_BRIEF_CHARS, PRESET_PROCEDURE, RUN_KINDS,
};
pub use own_tasks::{
    is_agent_todo, suggested_name, AgentTodoRow, NewAgentTodo, OPEN_TODOS, TODOS_A_DAY, TODO_CHARS,
    TODO_DEPTH, TODO_KEEP_DAYS, TODO_NOTE_CHARS, TODO_OWNER, TODO_WHEN_CHARS,
};
pub use owned::{
    git_author, git_commit_concern, git_commit_head, git_repo_key, key_of_ref, not_ownable_reason,
    ownable, owned_id, owned_key, owner_address, substack_host_key, substack_served_from,
    GitCommitHead, Judgement as OwnedJudgement, OwnableSource, OwnedSourceChange, OwnedSourceRow,
    GIT_PARENTS_NOT_FETCHED, NOT_OWNABLE, OWNABLE_SOURCES,
};
pub use photo::{
    keys_hash as photo_keys_hash, photo_day_lines, photos_missing, HeldPhoto, PhotoDayRecord,
    PhotoPointIn, StoredPhotoPoint,
};
pub use plugins::{Contribution, ContributionIn, PluginRow};
pub use privacy::{rules_match_text, PrivacyRule, PrivateMemory};
pub use provenance::{others_words, trust_for, Hop, Origin, OTHERS_WORDS_SOURCES};
pub use quarantine::{
    outside_proposal, proposed_work, reads_like_work, ProposedWork, QuarantineEntry, PROPOSAL_KINDS,
};
pub use raw_sql::{RawSqlClass, RAW_SQL_CLASSES, SQLITE_TABLES};
pub use recall::DayView;
pub use relationships::{DirectoryRow, RelationshipRow, RELATIONSHIP_KINDS};
pub use repair::{
    replacement_base, replacement_ref, CopyFinding, PhotoLedger, RepairApplied, RepairItem,
    RepairRun, RepairTarget, RepairWork, SameEvent, COPIES_KIND, PHOTO_DAYS_KIND,
    REPAIRABLE_SOURCES, REPAIR_MARK, REPAIR_WRITER,
};
pub use retire::{
    base_ref, RetireCounts, RetirementRow, RewriteJob, RETIRED_PREFIX, SUMMARY_KINDS,
};
pub use search::SearchHit;
pub use sees::{
    and_list, areas_but_health, kinds_in_both, kinds_seen, seen_kind, sees_label, switched_kinds,
    KindSeen, SeenKind, SeenLevel, Sees, TableKind, SEEN_KINDS, TABLE_KINDS,
};
pub use self_model::{Proposition, PROPOSITION_KINDS, SPHERES};
pub use sharing::{EffectiveGrant, DEFAULT_FRIEND, SHAREABLE_KINDS, SHARE_CLASSES};
pub use supervision::{
    AgentOpenTasks, AgentStop, Enforced, EntriesCursor, FinishedRun, MonthRuns, ReportRef,
    SettledThread, StopOutcome, WaitingEntries, GOVERNANCE_DECIDER, STOPPED_WHY, STOP_WHY_CHARS,
};
pub use sync::{SyncPage, PEER_CURSOR_KEYS};
pub use task_note::{
    split_task, split_work, task_line, NewTask, NoteEdit, NoteMark, NoteOutOfReach, NoteText,
    Split, TaskEdit, TaskNote, TaskText, TASK_LINE_CHARS,
};
pub use tasks::{
    CompletionOutcome, DoneBy, HandedOver, TaskRow, TaskTemplate, TASK_FREQUENCIES, TASK_KINDS,
};
pub use telemetry::{HealthBucket, LogRow};
pub use vectors::VectorHit;

use parking_lot::FairMutex;
use std::path::Path;
use std::sync::Mutex;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::time::now_utc;

/// Who is writing. Mandatory on every write — blackboard attribution is a
/// query, not a migration. Convention: `human:<name>`, `agent:<id>`,
/// `adapter:<id>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Actor {
    pub actor: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl Actor {
    pub fn new(actor: impl Into<String>) -> Self {
        Actor {
            actor: actor.into(),
            session_id: None,
        }
    }
}

/// One row of the change feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationRow {
    pub seq: i64,
    pub ts: String,
    pub actor: String,
    pub session_id: Option<String>,
    pub kind: String,
    pub payload: JsonValue,
}

pub struct Store {
    // FAIR mutex (2026-07-19): FIFO handoff means a grinding
    // consolidation batch queues BEHIND every waiting HTTP handler on
    // re-acquire — with the old unfair std mutex the grinder re-won the
    // lock every release and a 1-vCPU node 502'd for its whole boot
    // cycle even though every pass batched politely.
    conn: FairMutex<Connection>,
    /// The vault, PER VIEWER (0.5.71): an unlock belongs to whoever made
    /// it — one dashboard session, one API key, or the keyless loopback
    /// caller of a node with no login — and only that viewer's reads see
    /// `scope = 'private'`. Everyone else, and every read with no viewer
    /// (background passes, sync), stays LOCKED. Unlocks self-expire: a
    /// deadline per viewer, checked on read, no background task.
    vault_unlocks: Mutex<std::collections::HashMap<String, std::time::Instant>>,
    /// Sticky "the vec_chunks ANN index covers every embedded chunk" flag
    /// (vectors.rs). Once true it stays true — dual-write keeps parity and
    /// chunks are never deleted — so searches skip the coverage count.
    vec_ready: std::sync::atomic::AtomicBool,
    /// Mail is held (the daemon's `virtual_source::MailHold`: a private
    /// promotion an earlier version kept can't be told apart from any
    /// message). While it is, the mail readers — threads, counts, drafts,
    /// the raw-sql views (embers' queued matches too) — show a viewer whose
    /// vault is locked nothing, without relabelling anything. Set by the daemon
    /// each time it reads the hold; runtime only.
    mail_held: std::sync::atomic::AtomicBool,
}

/// The life areas a scoped key can be limited to. `private` is never one
/// of them — the vault is a separate, stricter gate.
pub const LIFE_AREAS: &[&str] = &["work", "personal", "family", "health"];

thread_local! {
    /// Whose vault view the read running on THIS thread gets. None = no
    /// viewer (background work), which reads LOCKED. Set only through
    /// `enter_viewer` / `ReadScope::enter`.
    static VIEWER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The read running on THIS thread is a request by a key that isn't
    /// the owner's (an agent's, a scoped or ordinary key, an ember's, a
    /// friend's): note readers leave boards out (`Store::note_guard`) — a
    /// board reaches an agent only through the board (`board_check`).
    /// Set only through `ReadScope::enter`.
    static BOARDS_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The read on THIS thread is for a key that may not read notes: a task's
    /// note is out of its reach, whatever it may see of the task. Set only
    /// through `ReadScope::enter`.
    static NOTES_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// SQL that leaves out the saved copies of the kinds the owner turned
    /// off for this reader (`sees.rs`), for `Store::episode_guard`. Set only
    /// through `ReadScope::enter`.
    static SAVED_HIDDEN: std::cell::RefCell<Option<std::sync::Arc<SavedHidden>>> =
        const { std::cell::RefCell::new(None) };
}

/// The memories a reader doesn't see because the owner turned their kind
/// off (`Sees::saved_hidden`): those of these sources, except the reports
/// `agent` wrote itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedHidden {
    sources: Vec<&'static str>,
    agent: Option<String>,
}

impl SavedHidden {
    /// SQL tail for an episode row aliased `alias` ("" = none).
    fn episode_sql(&self, alias: &str) -> String {
        let p = if alias.is_empty() {
            String::new()
        } else {
            format!("{alias}.")
        };
        let list = self
            .sources
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(",");
        match &self.agent {
            Some(agent) if self.sources.contains(&"agent") => format!(
                " AND ({p}source NOT IN ({list}) OR ({p}source = 'agent' AND {p}id IN (\
                 SELECT o.episode_id FROM episode_origin o JOIN agent_tasks t ON t.id = o.task \
                 WHERE t.agent_id = '{agent}')))"
            ),
            _ => format!(" AND {p}source NOT IN ({list})"),
        }
    }

    /// Its twin in Rust, for the checks after a read.
    pub fn hides(&self, label: &ContentLabel) -> bool {
        label.kind == "episode"
            && label
                .source
                .as_deref()
                .is_some_and(|s| self.sources.contains(&s))
            && !(label.source.as_deref() == Some("agent")
                && self.agent.is_some()
                && label.report_of == self.agent)
    }
}

/// Are boards left out of the note reads on this thread?
pub(crate) fn boards_hidden() -> bool {
    BOARDS_HIDDEN.with(|b| b.get())
}

/// Are notes left out of the reads on this thread?
pub(crate) fn notes_hidden() -> bool {
    NOTES_HIDDEN.with(|n| n.get())
}

/// What `episode_guard` adds for `SAVED_HIDDEN` ("" when nothing is).
pub(crate) fn saved_hidden_sql(alias: &str) -> String {
    SAVED_HIDDEN.with(|h| {
        h.borrow()
            .as_ref()
            .map(|h| h.episode_sql(alias))
            .unwrap_or_default()
    })
}

/// Do reads on this thread serve a key that ISN'T the owner's (the mark
/// `ReadScope::not_the_owner` sets — the same that hides boards)? Ask's
/// roster handles (daemon `agents/coordinator.rs`) show the owner's agents
/// only to the owner's own asks.
pub fn not_the_owners_request() -> bool {
    boards_hidden()
}

/// Is a compartment filter (an area-limited key's areas, a key's
/// compartments, an agent's clearance) narrowing reads on this thread? Ask
/// runs restricted under one (daemon `rlm.rs`), whatever else it was told.
pub fn reads_under_compartments() -> bool {
    compartments::current_compartments().is_some()
}

/// Restores the previous viewer when dropped.
pub struct ViewerGuard {
    previous: Option<String>,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        VIEWER.with(|v| *v.borrow_mut() = previous);
    }
}

/// Read as `viewer` on this thread until the guard drops: vault state is
/// looked up for that viewer alone. Per-THREAD like the area filter —
/// work handed to another thread carries it via `capture_read_scope`.
pub fn enter_viewer(viewer: &str) -> ViewerGuard {
    let previous = VIEWER.with(|v| v.borrow_mut().replace(viewer.to_string()));
    ViewerGuard { previous }
}

/// The viewer reads on this thread run as ("" when none is set).
fn current_viewer() -> String {
    VIEWER.with(|v| v.borrow().clone()).unwrap_or_default()
}

/// The viewer reads on this thread run as — the per-viewer vault's name for
/// it (`key:<id>`, `session:<digest>`, `local`; "" when none is set). For
/// what is kept per viewer beside the unlock: the supervisor digest's "since
/// you last looked" (daemon agents/supervision.rs). Never a secret: a
/// session is named by a digest of its cookie.
pub fn viewer_name() -> String {
    current_viewer()
}

/// Everything that narrows reads on a thread — the vault viewer and the
/// compartment filter (`compartments.rs`; an area-limited key's areas, an
/// agent's clearance) — so work moved to another thread or task reads
/// exactly as the request that started it (daemon `scoped.rs`). Work that
/// loses its scope reads with no viewer, i.e. LOCKED; it also loses any
/// compartment filter, which is why compartment-limited keys reach only
/// handlers that read inline or through the scoped helpers.
#[derive(Clone, Default)]
pub struct ReadScope {
    viewer: Option<String>,
    compartments: Option<std::sync::Arc<CompartmentFilter>>,
    /// A request by a key that isn't the owner's: no boards in note reads.
    boards_hidden: bool,
    /// No notes at all (`without_notes`).
    notes_hidden: bool,
    /// The saved copies of what the owner turned off for this reader.
    saved_hidden: Option<std::sync::Arc<SavedHidden>>,
}

/// The read scope in force on this thread.
pub fn capture_read_scope() -> ReadScope {
    ReadScope {
        viewer: VIEWER.with(|v| v.borrow().clone()),
        compartments: compartments::current_compartments(),
        boards_hidden: boards_hidden(),
        notes_hidden: notes_hidden(),
        saved_hidden: SAVED_HIDDEN.with(|h| h.borrow().clone()),
    }
}

impl ReadScope {
    /// A request's scope: its viewer, plus the life areas an area-limited
    /// key may see (unknown labels dropped, as in `enter_area_filter`).
    pub fn new(viewer: &str, areas: Option<&[String]>) -> Self {
        Self::with_compartments(viewer, areas.map(CompartmentFilter::areas_only))
    }

    /// A request's scope with a resolved compartment filter (None = no
    /// limit beyond the vault).
    pub fn with_compartments(viewer: &str, filter: Option<CompartmentFilter>) -> Self {
        ReadScope {
            viewer: Some(viewer.to_string()),
            compartments: filter.map(std::sync::Arc::new),
            boards_hidden: false,
            notes_hidden: false,
            saved_hidden: None,
        }
    }

    /// The same scope without the saved copies of what the owner turned off
    /// for `agent` (`Sees::saved_hidden`), its own reports kept.
    pub fn without_saved(mut self, sees: &Sees, agent: Option<&str>) -> Self {
        self.saved_hidden = sees.hides_saved(agent).map(std::sync::Arc::new);
        self
    }

    /// The same scope with this compartment filter in place of its own —
    /// for the kinds of data that carry only a life area, read for an agent
    /// cleared for no memory (daemon `agents/looks.rs`).
    pub fn within(mut self, filter: Option<CompartmentFilter>) -> Self {
        self.compartments = filter.map(std::sync::Arc::new);
        self
    }

    /// The same scope for a request by a key that ISN'T the owner's: note
    /// reads leave boards out (`Store::note_guard`).
    pub fn not_the_owner(mut self) -> Self {
        self.boards_hidden = true;
        self
    }

    /// The same scope without any note: for a task's words, read or changed
    /// for a key that may not do that with notes.
    pub fn without_notes(mut self) -> Self {
        self.notes_hidden = true;
        self
    }

    /// Make this the read scope of the current thread until the guard drops.
    pub fn enter(&self) -> ReadScopeGuard {
        let viewer = VIEWER.with(|v| std::mem::replace(&mut *v.borrow_mut(), self.viewer.clone()));
        let compartments = compartments::swap_compartments(self.compartments.clone());
        let boards_hidden = BOARDS_HIDDEN.with(|b| b.replace(self.boards_hidden));
        let notes_hidden = NOTES_HIDDEN.with(|n| n.replace(self.notes_hidden));
        let saved_hidden = SAVED_HIDDEN.with(|h| h.replace(self.saved_hidden.clone()));
        ReadScopeGuard {
            viewer: Some(viewer),
            compartments: Some(compartments),
            boards_hidden: Some(boards_hidden),
            notes_hidden: Some(notes_hidden),
            saved_hidden: Some(saved_hidden),
        }
    }
}

/// Restores the previous read scope when dropped.
pub struct ReadScopeGuard {
    viewer: Option<Option<String>>,
    compartments: Option<Option<std::sync::Arc<CompartmentFilter>>>,
    boards_hidden: Option<bool>,
    notes_hidden: Option<bool>,
    saved_hidden: Option<Option<std::sync::Arc<SavedHidden>>>,
}

impl Drop for ReadScopeGuard {
    fn drop(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            VIEWER.with(|v| *v.borrow_mut() = viewer);
        }
        if let Some(compartments) = self.compartments.take() {
            compartments::swap_compartments(compartments);
        }
        if let Some(hidden) = self.boards_hidden.take() {
            BOARDS_HIDDEN.with(|b| b.set(hidden));
        }
        if let Some(hidden) = self.notes_hidden.take() {
            NOTES_HIDDEN.with(|n| n.set(hidden));
        }
        if let Some(saved) = self.saved_hidden.take() {
            SAVED_HIDDEN.with(|h| *h.borrow_mut() = saved);
        }
    }
}

const SCHEMA_VERSION: i64 = 92;

const SCHEMA_V1: &str = "
    -- L2: append-only ground truth. Raw content lives on disk at
    -- content_ref; the whole graph is re-derivable from this table.
    CREATE TABLE episodes (
        id TEXT PRIMARY KEY,
        source TEXT NOT NULL,
        source_ref TEXT NOT NULL,
        kind TEXT NOT NULL,
        title TEXT NOT NULL DEFAULT '',
        actor TEXT NOT NULL,
        session_id TEXT,
        event_time TEXT,                 -- RFC 3339 UTC; NULL iff uncertainty='unknown'
        tz_offset_minutes INTEGER,       -- local offset at the event
        time_uncertainty TEXT NOT NULL,  -- exact|minute|hour|day|month|year|unknown
        ingest_time TEXT NOT NULL,
        trust TEXT NOT NULL,             -- self|imported|agent|untrusted
        scope TEXT NOT NULL,             -- work|personal|family|health|private
        content_ref TEXT,                -- path under the home root
        content_hash TEXT NOT NULL,
        UNIQUE(source, source_ref)
    );
    CREATE INDEX idx_episodes_event_time ON episodes(event_time);
    CREATE INDEX idx_episodes_source ON episodes(source, kind);

    -- L3: entities. merged_into implements reversible merges: resolution
    -- follows the chain at read time; reverting clears the pointer.
    CREATE TABLE entities (
        id TEXT PRIMARY KEY,
        type TEXT NOT NULL,
        name TEXT NOT NULL,
        scope TEXT NOT NULL,
        created_at TEXT NOT NULL,
        merged_into TEXT REFERENCES entities(id)
    );
    CREATE INDEX idx_entities_type_name ON entities(type, name);

    -- Identifying attributes drive cross-source identity: one owner per
    -- (kind, value) — the same email in git and ICS is the same Person.
    CREATE TABLE entity_attributes (
        entity_id TEXT NOT NULL REFERENCES entities(id),
        kind TEXT NOT NULL,
        value TEXT NOT NULL,
        UNIQUE(kind, value)
    );
    CREATE INDEX idx_entity_attributes_entity ON entity_attributes(entity_id);

    -- Provenance: which episodes mention/support which entities, and how.
    CREATE TABLE episode_entities (
        episode_id TEXT NOT NULL,
        entity_id TEXT NOT NULL,
        role TEXT NOT NULL,
        UNIQUE(episode_id, entity_id, role)
    );
    CREATE INDEX idx_episode_entities_entity ON episode_entities(entity_id);

    -- Bi-temporal edges (Graphiti's four timestamps). Contradicted edges
    -- are invalidated (t_invalid) or retracted (t_expired), never deleted.
    CREATE TABLE edges (
        id TEXT PRIMARY KEY,
        src TEXT NOT NULL,
        relation TEXT NOT NULL,
        dst TEXT NOT NULL,
        strength REAL NOT NULL DEFAULT 1.0,
        scope TEXT NOT NULL,
        t_valid TEXT,                    -- when the fact became true
        t_invalid TEXT,                  -- when it stopped being true (NULL = still true)
        t_created TEXT NOT NULL,         -- when we recorded it
        t_expired TEXT                   -- when we retracted the record (NULL = current)
    );
    CREATE INDEX idx_edges_src ON edges(src, relation);
    CREATE INDEX idx_edges_dst ON edges(dst, relation);

    CREATE TABLE edge_provenance (
        edge_id TEXT NOT NULL,
        episode_id TEXT NOT NULL,
        UNIQUE(edge_id, episode_id)
    );

    -- Reversible merge event log; bias to under-merge.
    CREATE TABLE merges (
        id TEXT PRIMARY KEY,
        winner_id TEXT NOT NULL,
        loser_id TEXT NOT NULL,
        confidence REAL NOT NULL,
        reason TEXT NOT NULL DEFAULT '',
        actor TEXT NOT NULL,
        merged_at TEXT NOT NULL,
        reverted_at TEXT
    );

    -- Low-confidence merge candidates await a human yes/no.
    CREATE TABLE merge_review_queue (
        id TEXT PRIMARY KEY,
        entity_a TEXT NOT NULL,
        entity_b TEXT NOT NULL,
        confidence REAL NOT NULL,
        reason TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        resolution TEXT,                 -- NULL=pending, merged|distinct
        UNIQUE(entity_a, entity_b)
    );

    -- The append-only write event log; the change feed reads this.
    CREATE TABLE mutations (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        ts TEXT NOT NULL,
        actor TEXT NOT NULL,
        session_id TEXT,
        idempotency_key TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL,
        payload TEXT NOT NULL
    );

    -- Agent-proposed memories land here, never directly in high-trust rows.
    CREATE TABLE quarantine (
        id TEXT PRIMARY KEY,
        proposed_at TEXT NOT NULL,
        actor TEXT NOT NULL,
        session_id TEXT,
        kind TEXT NOT NULL,
        content TEXT NOT NULL,           -- JSON
        status TEXT NOT NULL DEFAULT 'pending'  -- pending|accepted|rejected
    );

    -- L1: chunks for hybrid search. embedding stays NULL until Phase 1
    -- (sqlite-vec + local ONNX); the schema is vector-ready now.
    CREATE TABLE chunks (
        id TEXT PRIMARY KEY,
        episode_id TEXT NOT NULL,
        ord INTEGER NOT NULL,
        text TEXT NOT NULL,
        embedding BLOB,
        UNIQUE(episode_id, ord)
    );

    CREATE VIRTUAL TABLE episode_fts USING fts5(
        title,
        body,
        episode_id UNINDEXED,
        tokenize = 'porter unicode61'
    );
";

/// While the vault is locked, the RLM's raw-sql handle sees these TEMP
/// VIEWS instead of the base tables (temp schema resolves first). Episode/
/// entity/edge material is scope-filtered; audit surfaces whose payloads
/// may quote private content (mutations, ask_log) and the rules themselves
/// read as empty. Created and dropped inside one connection lock. Each table
/// shadowed here is `Filtered` in raw_sql.rs `RAW_SQL_CLASSES`; every other
/// table is read, or refused, by its class there.
const VAULT_SHADOW_VIEWS: &str = "
    CREATE TEMP VIEW episodes AS
        SELECT * FROM main.episodes WHERE scope != 'private' AND superseded_by IS NULL;
    CREATE TEMP VIEW entities AS
        SELECT * FROM main.entities WHERE scope != 'private' AND hidden_by IS NULL;
    CREATE TEMP VIEW entity_attributes AS
        SELECT a.* FROM main.entity_attributes a
        JOIN main.entities e ON e.id = a.entity_id
        WHERE e.scope != 'private' AND COALESCE(a.scope, '') != 'private';
    CREATE TEMP VIEW episode_entities AS
        SELECT ee.* FROM main.episode_entities ee
        JOIN main.episodes ep ON ep.id = ee.episode_id
        JOIN main.entities en ON en.id = ee.entity_id
        WHERE ep.scope != 'private' AND en.scope != 'private' AND ep.superseded_by IS NULL;
    CREATE TEMP VIEW edges AS
        SELECT * FROM main.edges WHERE scope != 'private';
    CREATE TEMP VIEW chunks AS
        SELECT c.* FROM main.chunks c
        JOIN main.episodes e ON e.id = c.episode_id
        WHERE e.scope != 'private' AND e.superseded_by IS NULL;
    CREATE TEMP VIEW vec_chunks AS
        SELECT * FROM main.vec_chunks WHERE 0;
    CREATE TEMP VIEW episode_fts AS
        SELECT f.title, f.body, f.episode_id FROM main.episode_fts f
        JOIN main.episodes e ON e.id = f.episode_id
        WHERE e.scope != 'private' AND e.superseded_by IS NULL;
    CREATE TEMP VIEW location_points AS
        SELECT p.* FROM main.location_points p
        JOIN main.episodes e ON e.id = p.episode_id
        WHERE e.scope != 'private';
    CREATE TEMP VIEW tasks AS
        SELECT * FROM main.tasks WHERE scope != 'private';
    CREATE TEMP VIEW mail_threads AS
        SELECT * FROM main.mail_threads WHERE scope != 'private';
    -- A draft or a queued match shows only when its thread is here and not
    -- private: the thread it names, else the one its message joined on this
    -- node. One whose thread can't be found (none named or joined, or one
    -- not here) is left out: nothing says whether it is private.
    CREATE TEMP VIEW mail_drafts AS
        SELECT d.* FROM main.mail_drafts d
        WHERE COALESCE(d.thread_id,
                       (SELECT tm.thread_id FROM main.mail_thread_messages tm
                        WHERE tm.message_id = d.reply_to))
              IN (SELECT id FROM main.mail_threads WHERE scope != 'private');
    CREATE TEMP VIEW mail_matches AS
        SELECT m.* FROM main.mail_matches m
        WHERE COALESCE(m.thread_id,
                       (SELECT tm.thread_id FROM main.mail_thread_messages tm
                        WHERE tm.message_id = m.message_id))
              IN (SELECT id FROM main.mail_threads WHERE scope != 'private');
    CREATE TEMP VIEW notes_index AS
        SELECT * FROM main.notes_index WHERE scope != 'private';
    CREATE TEMP VIEW note_mentions AS
        SELECT m.* FROM main.note_mentions m
        JOIN main.notes_index n ON n.id = m.note_id
        WHERE n.scope != 'private';
    CREATE TEMP VIEW task_mentions AS
        SELECT m.* FROM main.task_mentions m
        JOIN main.tasks t ON t.id = m.task_id
        WHERE t.scope != 'private';
    CREATE TEMP VIEW social_connections AS
        SELECT * FROM main.social_connections;
    CREATE TEMP VIEW semantic_pairs AS
        SELECT p.* FROM main.semantic_pairs p
        JOIN main.episodes ea ON ea.id = p.a
        JOIN main.episodes eb ON eb.id = p.b
        WHERE ea.scope != 'private' AND eb.scope != 'private'
          AND ea.superseded_by IS NULL AND eb.superseded_by IS NULL;
    CREATE TEMP VIEW notes_fts AS
        SELECT f.title, f.body, f.note_id FROM main.notes_fts f
        JOIN main.notes_index n ON n.id = f.note_id
        WHERE n.scope != 'private';
    CREATE TEMP VIEW metric_points AS
        SELECT p.* FROM main.metric_points p
        JOIN main.episodes e ON e.id = p.episode_id
        WHERE e.scope != 'private';
    CREATE TEMP VIEW relationships AS
        SELECT r.* FROM main.relationships r
        JOIN main.entities e ON e.id = r.entity_id
        WHERE e.scope != 'private';
    CREATE TEMP VIEW self_model AS
        SELECT * FROM main.self_model WHERE sphere != 'private';
    CREATE TEMP VIEW opportunities AS
        SELECT o.* FROM main.opportunities o
        JOIN main.episodes e ON e.id = o.episode_id
        JOIN main.self_model s ON s.id = o.seeking_id
        WHERE e.scope != 'private' AND s.sphere != 'private' AND e.superseded_by IS NULL;
    -- goals scope by `sphere`, and a goal's watch queries and catches go with it
    CREATE TEMP VIEW intents AS
        SELECT * FROM main.intents WHERE sphere IS NOT 'private';
    CREATE TEMP VIEW standing_queries AS
        SELECT q.* FROM main.standing_queries q
        WHERE q.intent_id IN (SELECT id FROM main.intents WHERE sphere IS NOT 'private');
    CREATE TEMP VIEW intent_matches AS
        SELECT m.* FROM main.intent_matches m
        WHERE m.intent_id IN (SELECT id FROM main.intents WHERE sphere IS NOT 'private')
          AND m.episode_id IN (SELECT id FROM main.episodes
                               WHERE scope != 'private' AND superseded_by IS NULL);
    CREATE TEMP VIEW mutations AS SELECT * FROM main.mutations WHERE 0;
    CREATE TEMP VIEW quarantine AS SELECT * FROM main.quarantine WHERE 0;
    CREATE TEMP VIEW ask_log AS
        SELECT * FROM main.ask_log
        WHERE COALESCE(thread, id) NOT IN
            (SELECT COALESCE(thread, id) FROM main.ask_log WHERE sensitive != 0);
    CREATE TEMP VIEW llm_usage AS SELECT * FROM main.llm_usage WHERE 0;
    CREATE TEMP VIEW privacy_rules AS SELECT * FROM main.privacy_rules WHERE 0;
";
/// With the vault OPEN the raw-sql handle still never sees retired or
/// replaced memories, nor entities a retirement hid (D.12). episode_fts
/// is left unshadowed here — MATCH can't run against a view — so a raw
/// full-text query reaches retired rows only if it never joins episodes.
/// Dropped by VAULT_SHADOW_DROP (a superset).
const LIVE_SHADOW_VIEWS: &str = "
    CREATE TEMP VIEW episodes AS
        SELECT * FROM main.episodes WHERE superseded_by IS NULL;
    CREATE TEMP VIEW entities AS
        SELECT * FROM main.entities WHERE hidden_by IS NULL;
    CREATE TEMP VIEW episode_entities AS
        SELECT ee.* FROM main.episode_entities ee
        JOIN main.episodes ep ON ep.id = ee.episode_id
        WHERE ep.superseded_by IS NULL;
    CREATE TEMP VIEW chunks AS
        SELECT c.* FROM main.chunks c
        JOIN main.episodes e ON e.id = c.episode_id
        WHERE e.superseded_by IS NULL;
    CREATE TEMP VIEW semantic_pairs AS
        SELECT p.* FROM main.semantic_pairs p
        JOIN main.episodes ea ON ea.id = p.a
        JOIN main.episodes eb ON eb.id = p.b
        WHERE ea.superseded_by IS NULL AND eb.superseded_by IS NULL;
";
const VAULT_SHADOW_DROP: &str = "
    DROP VIEW IF EXISTS temp.mail_threads;
    DROP VIEW IF EXISTS temp.location_points;
    DROP VIEW IF EXISTS temp.episodes;
    DROP VIEW IF EXISTS temp.entities;
    DROP VIEW IF EXISTS temp.entity_attributes;
    DROP VIEW IF EXISTS temp.episode_entities;
    DROP VIEW IF EXISTS temp.edges;
    DROP VIEW IF EXISTS temp.chunks;
    DROP VIEW IF EXISTS temp.vec_chunks;
    DROP VIEW IF EXISTS temp.episode_fts;
    DROP VIEW IF EXISTS temp.mutations;
    DROP VIEW IF EXISTS temp.quarantine;
    DROP VIEW IF EXISTS temp.ask_log;
    DROP VIEW IF EXISTS temp.llm_usage;
    DROP VIEW IF EXISTS temp.privacy_rules;
    DROP VIEW IF EXISTS temp.self_model;
    DROP VIEW IF EXISTS temp.opportunities;
    DROP VIEW IF EXISTS temp.tasks;
    DROP VIEW IF EXISTS temp.notes_index;
    DROP VIEW IF EXISTS temp.notes_fts;
    DROP VIEW IF EXISTS temp.metric_points;
    DROP VIEW IF EXISTS temp.relationships;
    DROP VIEW IF EXISTS temp.note_mentions;
    DROP VIEW IF EXISTS temp.task_mentions;
    DROP VIEW IF EXISTS temp.social_connections;
    DROP VIEW IF EXISTS temp.semantic_pairs;
    DROP VIEW IF EXISTS temp.mail_drafts;
    DROP VIEW IF EXISTS temp.mail_matches;
    DROP VIEW IF EXISTS temp.intents;
    DROP VIEW IF EXISTS temp.standing_queries;
    DROP VIEW IF EXISTS temp.intent_matches;
";

/// While mail is held (`Store::mail_held`), a read that hides private rows
/// sees no mail thread, no draft (of a thread, or an ember's of a message)
/// and no message queued for an ember: any of them can be the message the
/// hold is for. Created after VAULT_SHADOW_VIEWS, replacing its
/// mail_threads, mail_drafts and mail_matches views; dropped by
/// VAULT_SHADOW_DROP.
const MAIL_HELD_SHADOW_VIEWS: &str = "
    DROP VIEW IF EXISTS temp.mail_threads;
    DROP VIEW IF EXISTS temp.mail_drafts;
    DROP VIEW IF EXISTS temp.mail_matches;
    CREATE TEMP VIEW mail_threads AS SELECT * FROM main.mail_threads WHERE 0;
    CREATE TEMP VIEW mail_drafts AS SELECT * FROM main.mail_drafts WHERE 0;
    CREATE TEMP VIEW mail_matches AS SELECT * FROM main.mail_matches WHERE 0;
";

/// For a request by a key that isn't the owner's (`boards_hidden`, v79),
/// raw SQL sees no board, as the note readers don't (`Store::note_guard`):
/// a board reaches an agent only through the board tool. Created after
/// VAULT_SHADOW_VIEWS, replacing its notes_index, notes_fts and
/// note_mentions views; dropped by VAULT_SHADOW_DROP.
const BOARDS_HIDDEN_SHADOW_VIEWS: &str = "
    DROP VIEW IF EXISTS temp.notes_index;
    DROP VIEW IF EXISTS temp.notes_fts;
    DROP VIEW IF EXISTS temp.note_mentions;
    CREATE TEMP VIEW notes_index AS
        SELECT * FROM main.notes_index WHERE scope != 'private' AND kind != 'board';
    CREATE TEMP VIEW notes_fts AS
        SELECT f.title, f.body, f.note_id FROM main.notes_fts f
        JOIN main.notes_index n ON n.id = f.note_id
        WHERE n.scope != 'private' AND n.kind != 'board';
    CREATE TEMP VIEW note_mentions AS
        SELECT m.* FROM main.note_mentions m
        JOIN main.notes_index n ON n.id = m.note_id
        WHERE n.scope != 'private' AND n.kind != 'board';
";

/// Register the sqlite-vec extension for every connection this process
/// opens — must run before the first `Connection::open` so the v49
/// `vec_chunks` vec0 table exists on migration and reopen alike.
fn register_sqlite_vec() {
    static VEC_INIT: std::sync::Once = std::sync::Once::new();
    VEC_INIT.call_once(|| unsafe {
        // sqlite-vec's init fn has the standard extension signature but is
        // typed against its own bindings — transmute to rusqlite's ffi
        // types (identical ABI) for auto_extension.
        type InitFn = unsafe extern "C" fn(
            *mut rusqlite::ffi::sqlite3,
            *mut *mut std::os::raw::c_char,
            *const rusqlite::ffi::sqlite3_api_routines,
        ) -> std::os::raw::c_int;
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<*const (), InitFn>(
            sqlite_vec::sqlite3_vec_init as *const (),
        )));
    });
}

/// A migration's added columns, each `(table, column, declaration)` added
/// only when the table lacks it: a file an earlier build of the same change
/// made, or one whose `user_version` was put back, already has them, and
/// `ALTER TABLE … ADD COLUMN` on a column that exists fails the open.
/// Does `table` have `column`?
fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(conn.query_row(
        &format!("SELECT COUNT(*) > 0 FROM pragma_table_info('{table}') WHERE name = ?1"),
        [column],
        |r| r.get(0),
    )?)
}

/// Run `sql` with the trigger `name` set aside (dropped, then made again
/// from its own stored text), in one savepoint: a migration's backfill that
/// must not fire it — a relay stamp's, which would send every row it touches
/// to the peers again. No such trigger: `sql` runs as it is.
fn without_trigger(conn: &Connection, name: &str, sql: &str) -> Result<()> {
    let made: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    conn.execute_batch("SAVEPOINT without_trigger")?;
    let run = || -> Result<()> {
        if made.is_some() {
            conn.execute_batch(&format!("DROP TRIGGER {name}"))?;
        }
        conn.execute_batch(sql)?;
        if let Some(made) = &made {
            conn.execute_batch(made)?;
        }
        Ok(())
    };
    match run() {
        Ok(()) => {
            conn.execute_batch("RELEASE without_trigger")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO without_trigger; RELEASE without_trigger");
            Err(e)
        }
    }
}

fn add_missing_columns(conn: &Connection, columns: &[(&str, &str, &str)]) -> Result<()> {
    for (table, column, decl) in columns {
        let has: bool = conn.query_row(
            &format!("SELECT COUNT(*) > 0 FROM pragma_table_info('{table}') WHERE name = ?1"),
            [column],
            |r| r.get(0),
        )?;
        if !has {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
        }
    }
    Ok(())
}

impl Store {
    /// Open (or create) the store, running migrations as needed.
    pub fn open(path: &Path) -> Result<Self> {
        register_sqlite_vec();
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version < 1 {
            conn.execute_batch(SCHEMA_V1)?;
        }
        if version < 2 {
            // v2: identities can carry a context — the scope material
            // flowing through that identity should default to (e.g. a
            // company email is `work`, a personal one `personal`).
            conn.execute_batch("ALTER TABLE entity_attributes ADD COLUMN scope TEXT;")?;
        }
        if version < 3 {
            // v3: intents — standing queries watched by the consolidation
            // cycle; matches are the cascade seeds (expanded lazily when
            // viewed, not eagerly on match).
            conn.execute_batch(
                "CREATE TABLE intents (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL UNIQUE,
                     query TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     last_checked TEXT,
                     last_seq INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE intent_matches (
                     intent_id TEXT NOT NULL,
                     episode_id TEXT NOT NULL,
                     found_at TEXT NOT NULL,
                     seen INTEGER NOT NULL DEFAULT 0,
                     UNIQUE(intent_id, episode_id)
                 );",
            )?;
        }
        if version < 4 {
            // v4: idle-time LLM scope classification tracks which episodes
            // it has already judged (0 = coarse label only).
            conn.execute_batch(
                "ALTER TABLE episodes ADD COLUMN scope_classified INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 5 {
            // v5: idle-time entity extraction tracks which prose episodes
            // have been mined for Person/Org/Project/Place mentions.
            conn.execute_batch(
                "ALTER TABLE episodes ADD COLUMN extracted INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 6 {
            // v6: full traces of deep queries — chat history for the Ask
            // panel and the raw material for the QA/improvement loop.
            conn.execute_batch(
                "CREATE TABLE ask_log (
                     id TEXT PRIMARY KEY,
                     ts TEXT NOT NULL,
                     actor TEXT NOT NULL,
                     question TEXT NOT NULL,
                     status TEXT NOT NULL DEFAULT 'running', -- running|ok|error
                     answer TEXT,
                     error TEXT,
                     citations TEXT,            -- JSON array
                     transcript TEXT,           -- JSON array of tool rounds
                     rounds INTEGER NOT NULL DEFAULT 0,
                     duration_ms INTEGER
                 );
                 CREATE INDEX idx_ask_log_ts ON ask_log(ts DESC);",
            )?;
        }
        if version < 7 {
            // v7: the source registry — one row per data source, formalizing
            // the materialized/virtualized distinction. Materialized rows are
            // synced from the episode log; virtual rows (HearthFS mounts,
            // federated APIs, other brains) are registered explicitly and
            // surface as RLM tool handles rather than episodes.
            conn.execute_batch(
                "CREATE TABLE sources (
                     name TEXT PRIMARY KEY,
                     kind TEXT NOT NULL DEFAULT 'materialized', -- materialized|virtual
                     adapter TEXT,
                     config TEXT,                -- JSON, adapter/connection specific
                     capabilities TEXT,          -- JSON array (virtual: tool handles)
                     first_seen TEXT NOT NULL,
                     last_refresh TEXT,
                     episode_count INTEGER NOT NULL DEFAULT 0
                 );",
            )?;
        }
        if version < 8 {
            // v8: privacy rules — patterns that force scope=private, both
            // retroactively (at rule creation) and at ingest. The vault
            // switch itself is runtime state, not schema.
            conn.execute_batch(
                "CREATE TABLE privacy_rules (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,   -- domain|entity|place|term
                     pattern TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     actor TEXT NOT NULL,
                     UNIQUE(kind, pattern)
                 );",
            )?;
        }
        if version < 9 {
            // v9: vault-gate the Ask history. An ask that ran while the
            // vault was unlocked may quote private episodes in its answer or
            // transcript, so it is hidden from the Ask history/detail while
            // locked. New rows get the accurate flag at ask_start; existing
            // rows are conservatively flagged sensitive (their vault state at
            // run time is unknowable).
            conn.execute_batch(
                "ALTER TABLE ask_log ADD COLUMN sensitive INTEGER NOT NULL DEFAULT 0;
                 UPDATE ask_log SET sensitive = 1;",
            )?;
        }
        if version < 10 {
            // v10: multi-turn Ask. A follow-up question carries the ROOT
            // ask id of its conversation in `thread` (NULL = standalone or
            // thread root), so history can replay whole conversations and
            // the RLM gets prior turns as context.
            conn.execute_batch("ALTER TABLE ask_log ADD COLUMN thread TEXT;")?;
        }
        if version < 11 {
            // v11: the location index behind the Atlas. Derived from
            // episode content (photo GPS lines, workout GPX starts) at
            // consolidation — rebuildable, like every index (law #1).
            // Reads MUST join episodes for the vault scope guard.
            conn.execute_batch(
                "CREATE TABLE location_points (
                     episode_id TEXT NOT NULL,
                     ts TEXT,
                     day TEXT NOT NULL,
                     lat REAL NOT NULL,
                     lon REAL NOT NULL
                 );
                 CREATE INDEX idx_location_points_day ON location_points(day);
                 CREATE INDEX idx_location_points_episode ON location_points(episode_id);
                 ALTER TABLE episodes ADD COLUMN location_scanned INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 12 {
            // v12: episodes.fts_rowid — a direct pointer into episode_fts.
            // FTS5 cannot index equality on a plain column, so every
            // `JOIN episode_fts ON f.episode_id = e.id` was a full FTS
            // scan PER ROW (quadratic; at 66k episodes the extraction
            // query froze the daemon for minutes each cycle). Rowid
            // probes are O(log n). Backfill uses ONE FTS scan via a
            // temp map — the naive correlated subquery would itself be
            // quadratic.
            conn.execute_batch(
                "ALTER TABLE episodes ADD COLUMN fts_rowid INTEGER;
                 CREATE TEMP TABLE fts_map AS SELECT rowid AS r, episode_id FROM episode_fts;
                 CREATE INDEX temp.idx_fts_map ON fts_map(episode_id);
                 UPDATE episodes SET fts_rowid =
                     (SELECT r FROM temp.fts_map WHERE episode_id = episodes.id);
                 DROP TABLE temp.fts_map;",
            )?;
        }
        if version < 13 {
            // v13: edge strength was never incremented — all 37k edges
            // sat at 1.0, so "strongest first" ordering was arbitrary
            // (rowid ties → ancient one-off correspondents topped the
            // constellation). Backfill from edge_provenance, which has
            // recorded every supporting episode all along; assert_edge
            // now increments going forward.
            conn.execute_batch(
                "UPDATE edges SET strength = MAX(1, COALESCE(
                     (SELECT COUNT(*) FROM edge_provenance ep WHERE ep.edge_id = edges.id), 1));",
            )?;
        }
        if version < 14 {
            // v14: the epistemic ledger + the reasoning layer's tables.
            // `derivation` marks HOW something entered the record:
            //   observed — absorbed from a data flow (the adapters);
            //   declared — a human stated it directly (tasks, notes,
            //              confirmed propositions);
            //   inferred — a conclusion Hearthloom reached by layering
            //              information (digests, chapters, cascades,
            //              opportunities). Inferred rows must cite the
            //              observed episodes they reasoned from, and Ask
            //              can be told to ignore them entirely.
            // Backfill is deterministic: only the consolidation source has
            // ever written inferred material. Aggregates that are plain
            // arithmetic (health_day rollups) stay `observed` — inferred
            // is reserved for semantic layering (the design log).
            conn.execute_batch(
                "ALTER TABLE episodes ADD COLUMN derivation TEXT NOT NULL DEFAULT 'observed';
                 UPDATE episodes SET derivation = 'inferred' WHERE source = 'consolidation';

                 -- Human-declared entity importance (0 = unset, 1..3). Ranking
                 -- surfaces use max(declared, observed strength) — the sky
                 -- should show your mother, not your busiest mailing list.
                 ALTER TABLE entities ADD COLUMN declared_importance INTEGER NOT NULL DEFAULT 0;

                 -- Intent decomposition: an idle LLM pass splits each goal
                 -- into a few standing queries, matched by FTS or embedding.
                 ALTER TABLE intents ADD COLUMN decomposed INTEGER NOT NULL DEFAULT 0;
                 CREATE TABLE standing_queries (
                     id TEXT PRIMARY KEY,
                     intent_id TEXT NOT NULL,
                     query TEXT NOT NULL,
                     embedding BLOB,
                     created_at TEXT NOT NULL,
                     UNIQUE(intent_id, query)
                 );

                 -- Cascades expand fresh matches once, at idle. The pre-v14
                 -- backlog is marked handled: no LLM spend on old news.
                 ALTER TABLE intent_matches ADD COLUMN cascaded INTEGER NOT NULL DEFAULT 0;
                 UPDATE intent_matches SET cascaded = 1;
                 -- timeline_notable probes matches per episode; without
                 -- this the EXISTS is a table scan per outer row.
                 CREATE INDEX idx_intent_matches_episode ON intent_matches(episode_id);

                 -- The self-model: one proposition per row, grown from
                 -- episode evidence at idle (origin=inferred, status=
                 -- proposed) or stated by the human (origin=declared).
                 -- Confirmation is recorded without laundering the origin.
                 CREATE TABLE self_model (
                     id TEXT PRIMARY KEY,
                     sphere TEXT NOT NULL,        -- scope vocabulary: work|personal|family|health|private
                     kind TEXT NOT NULL,          -- identity|offering|seeking|strength|constraint
                     text TEXT NOT NULL,
                     origin TEXT NOT NULL,        -- declared|inferred
                     status TEXT NOT NULL DEFAULT 'proposed',  -- proposed|confirmed|retired|rejected
                     evidence TEXT,               -- JSON array of episode ids
                     embedding BLOB,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     confirmed_at TEXT
                 );

                 -- Confirmed `seeking` propositions matched against new
                 -- episodes at idle; keep mints a kind=opportunity episode.
                 CREATE TABLE opportunities (
                     id TEXT PRIMARY KEY,
                     seeking_id TEXT NOT NULL REFERENCES self_model(id),
                     episode_id TEXT NOT NULL,
                     score REAL NOT NULL,
                     reason TEXT,
                     status TEXT NOT NULL DEFAULT 'pending',  -- pending|kept|dismissed
                     found_at TEXT NOT NULL,
                     resolved_at TEXT,
                     UNIQUE(seeking_id, episode_id)
                 );

                 -- Watermarks for consolidation passes that scan the
                 -- mutations feed (opportunities, merge candidates).
                 CREATE TABLE consolidation_state (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );",
            )?;
        }
        if version < 15 {
            // v15: the productivity layer — the present is operational
            // tables (mutable rows, daemon-written, mutation-logged, the
            // intents precedent); the past stays episodes. Completing a
            // task / settling a note MINTS an episode; these tables are
            // never themselves the record.
            conn.execute_batch(
                "CREATE TABLE tasks (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL DEFAULT 'plain',   -- plain|checklist|workout|form
                     description TEXT NOT NULL,
                     payload TEXT,              -- JSON: list items / exercises / form values
                     template_id TEXT,          -- form tasks: the defining template
                     frequency TEXT NOT NULL DEFAULT 'one-time', -- one-time|daily|weekly|monthly
                     scope TEXT NOT NULL DEFAULT 'personal',
                     goal_id TEXT,              -- linked intent (goals ARE intents)
                     status TEXT NOT NULL DEFAULT 'open',  -- open|done|backlog|deleted
                     remind_at TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     completed_at TEXT,
                     linked_note TEXT           -- note created at completion
                 );
                 CREATE INDEX idx_tasks_status ON tasks(status, remind_at);

                 -- User-defined structured task types (codi's hashtag
                 -- polymorphism, made explicit): fields is a JSON array of
                 -- {key, label, type: text|number|select|checkbox, options?}.
                 CREATE TABLE task_templates (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL UNIQUE,
                     fields TEXT NOT NULL,
                     note_on_complete INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL
                 );

                 -- Notes are markdown FILES under ~/.hearthloom/notes/;
                 -- this is only their index (+ notes_fts). Versioned for
                 -- optimistic locking; settling snapshots an episode.
                 CREATE TABLE notes_index (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     slug TEXT NOT NULL UNIQUE,
                     path TEXT NOT NULL,
                     scope TEXT NOT NULL DEFAULT 'personal',
                     version INTEGER NOT NULL DEFAULT 1,
                     status TEXT NOT NULL DEFAULT 'active', -- active|archived|deleted
                     linked_task TEXT,
                     tags TEXT,                 -- JSON array
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     settled_at TEXT
                 );
                 CREATE VIRTUAL TABLE notes_fts USING fts5(
                     title, body, note_id UNINDEXED, tokenize = 'porter unicode61'
                 );

                 -- Derived numeric series from structured episodes
                 -- (workout volume, task completions) — rebuildable, like
                 -- every index; Pulse and vquery-style reads live here.
                 CREATE TABLE metric_points (
                     episode_id TEXT NOT NULL,
                     day TEXT NOT NULL,
                     metric TEXT NOT NULL,
                     value REAL NOT NULL,
                     unit TEXT,
                     UNIQUE(episode_id, metric)
                 );
                 CREATE INDEX idx_metric_points_metric ON metric_points(metric, day);

                 -- Goals ARE intents, grown up: prose description, life
                 -- sphere, status, optional target date.
                 ALTER TABLE intents ADD COLUMN description TEXT;
                 ALTER TABLE intents ADD COLUMN status TEXT NOT NULL DEFAULT 'active';
                 ALTER TABLE intents ADD COLUMN sphere TEXT;
                 ALTER TABLE intents ADD COLUMN target_date TEXT;",
            )?;
        }
        if version < 16 {
            // v16: task tags — codi's hashtag flow, kept: typing
            // "#urgent buy filters #home" tags the task and cleans the
            // description; #urgent/#important drive ordering, #daily/
            // #weekly/#monthly set frequency, #checklist/#workout set
            // the kind, and #<template-name> binds a form template
            // ("data definition requirements"). Notes already carry tags.
            conn.execute_batch("ALTER TABLE tasks ADD COLUMN tags TEXT;")?;
        }
        if version < 17 {
            // v17: note access counter (codi's note_views, minimally) —
            // "most-accessed" is the Notes dial's label priority. A
            // telemetry counter like the intents watermark, not a
            // mutation-logged write.
            conn.execute_batch(
                "ALTER TABLE notes_index ADD COLUMN views INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 18 {
            // v18: note origin — HOW a note got here ('hearthloom' =
            // written in the app, 'codi' = the one-time harvest; future
            // importers: 'notion', …). Provenance for the working set,
            // mirroring what episodes.source does for the record.
            conn.execute_batch(
                "ALTER TABLE notes_index ADD COLUMN origin TEXT NOT NULL DEFAULT 'hearthloom';",
            )?;
        }
        if version < 19 {
            // v19: templates are a KIND of note (Jon) — a markdown file
            // with a ---template frontmatter block (form fields,
            // note-on-complete) and a {{placeholder}} skeleton body.
            // The task system selects from template notes; the old
            // task_templates table is retired (never used live).
            conn.execute_batch(
                "ALTER TABLE notes_index ADD COLUMN kind TEXT NOT NULL DEFAULT 'note';",
            )?;
        }
        if version < 20 {
            // v20: relationships — how the human relates to the people
            // and orgs that matter. Kinds are PREDICTED at idle from
            // episode evidence (origin=inferred, status=proposed) and
            // confirmed by the human, or declared outright; origin is
            // never laundered (the self-model discipline). t_valid/
            // t_invalid make endings history, not deletions.
            conn.execute_batch(
                "CREATE TABLE relationships (
                     id TEXT PRIMARY KEY,
                     entity_id TEXT NOT NULL,
                     kind TEXT NOT NULL,        -- friend|family|colleague|collaborator|client|investor|advisor|acquaintance|service
                     origin TEXT NOT NULL,      -- declared|inferred
                     status TEXT NOT NULL DEFAULT 'proposed', -- proposed|confirmed|rejected|ended
                     evidence TEXT,             -- JSON episode ids (inferred)
                     note TEXT,                 -- freeform: how you met, context
                     t_valid TEXT,
                     t_invalid TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     UNIQUE(entity_id, kind)
                 );
                 CREATE INDEX idx_relationships_entity ON relationships(entity_id);",
            )?;
        }
        if version < 21 {
            // v21: note mentions — @[Name] tokens in note bodies resolve
            // to entities in a LINK TABLE, so "notes about Priya" is a
            // query, never a scan of markdown files. Derived + rebuilt
            // on every save; the file remains the truth.
            conn.execute_batch(
                "CREATE TABLE note_mentions (
                     note_id TEXT NOT NULL,
                     entity_id TEXT NOT NULL,
                     UNIQUE(note_id, entity_id)
                 );
                 CREATE INDEX idx_note_mentions_entity ON note_mentions(entity_id);",
            )?;
        }
        if version < 22 {
            // v22: task mentions — the note_mentions pattern for tasks
            // ("Send report to @[Sam]"). Derived from the description on
            // every add/edit; "tasks about Ali" is a query, never a scan.
            conn.execute_batch(
                "CREATE TABLE task_mentions (
                     task_id TEXT NOT NULL,
                     entity_id TEXT NOT NULL,
                     UNIQUE(task_id, entity_id)
                 );
                 CREATE INDEX idx_task_mentions_entity ON task_mentions(entity_id);",
            )?;
        }
        if version < 23 {
            // v23: the social-connections registry — network friend/
            // follow lists (Facebook first) WITHOUT minting entities.
            // 3k mostly-casual names as evidence-less Person rows would
            // pollute mentions/browse/merge-scan; instead they surface
            // as dossier chips + "beyond the tiers" search hits, and
            // materialize into an entity only on an explicit human
            // gesture (or by actually interacting — messages/tags).
            conn.execute_batch(
                "CREATE TABLE social_connections (
                     network TEXT NOT NULL,
                     name TEXT NOT NULL,
                     connected_at TEXT,
                     ended_at TEXT,
                     status TEXT NOT NULL DEFAULT 'active', -- active|removed
                     UNIQUE(network, name)
                 );
                 CREATE INDEX idx_social_connections_name
                     ON social_connections(name COLLATE NOCASE);",
            )?;
        }
        if version < 24 {
            // v24: the Galaxy's semantic comet pairs — nearest-neighbor
            // notable episodes ACROSS sources, recomputed at idle from
            // existing chunk embeddings (derived + rebuildable; law #3:
            // never computed on the view's query path).
            conn.execute_batch(
                "CREATE TABLE semantic_pairs (
                     a TEXT NOT NULL,
                     b TEXT NOT NULL,
                     score REAL NOT NULL,
                     computed_at TEXT NOT NULL,
                     UNIQUE(a, b)
                 );",
            )?;
        }
        if version < 25 {
            // v25: registry rows carry what the network knows about the
            // connection — LinkedIn exports company/position/email per
            // row, which is the "which Maria?" answer for 30k names
            // that will mostly never become entities.
            conn.execute_batch(
                "ALTER TABLE social_connections ADD COLUMN company TEXT;
                 ALTER TABLE social_connections ADD COLUMN position TEXT;
                 ALTER TABLE social_connections ADD COLUMN handle TEXT;",
            )?;
        }
        if version < 26 {
            // v26: notes carry their source-native id (Notion page-id,
            // future importers) — re-imports become idempotent UPSERTS:
            // changed pages update in place, unchanged skip, nothing
            // duplicates. The episode source_ref discipline, for notes.
            conn.execute_batch(
                "ALTER TABLE notes_index ADD COLUMN origin_ref TEXT;
                 CREATE INDEX idx_notes_origin_ref ON notes_index(origin, origin_ref);",
            )?;
        }
        if version < 27 {
            // v27: note dates become NULLABLE — an import whose source
            // carries no dates records NULL (honest "unknown"), never
            // the import moment masquerading as activity (Jon
            // 2026-07-10). NULLs sort as OLDEST under recency (SQLite
            // DESC puts NULLs last). Created-but-no-modified sources
            // get modified=created at the importer. Rebuild (SQLite
            // can't drop NOT NULL) + the one-time cleanup of the
            // 2026-07-10 notion import stamps.
            conn.execute_batch(
                "CREATE TABLE notes_index_v27 (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     slug TEXT NOT NULL UNIQUE,
                     path TEXT NOT NULL,
                     scope TEXT NOT NULL DEFAULT 'personal',
                     version INTEGER NOT NULL DEFAULT 1,
                     status TEXT NOT NULL DEFAULT 'active',
                     linked_task TEXT,
                     tags TEXT,
                     created_at TEXT,
                     updated_at TEXT,
                     settled_at TEXT,
                     views INTEGER NOT NULL DEFAULT 0,
                     origin TEXT NOT NULL DEFAULT 'hearthloom',
                     kind TEXT NOT NULL DEFAULT 'note',
                     origin_ref TEXT
                 );
                 INSERT INTO notes_index_v27 SELECT * FROM notes_index;
                 DROP TABLE notes_index;
                 ALTER TABLE notes_index_v27 RENAME TO notes_index;
                 CREATE INDEX idx_notes_origin_ref ON notes_index(origin, origin_ref);
                 UPDATE notes_index SET created_at = NULL, updated_at = NULL
                  WHERE origin = 'notion'
                    AND substr(created_at, 1, 10) = '2026-07-10'
                    AND substr(updated_at, 1, 10) = '2026-07-10';",
            )?;
        }
        if version < 28 {
            // v28: a goal may reference a PROJECT (the Project entity it
            // advances) — the goals rail shows "project: X"; projects
            // are containers, goals are aims (kept distinct, Jon).
            conn.execute_batch("ALTER TABLE intents ADD COLUMN project_id TEXT;")?;
        }
        if version < 29 {
            // v29: goals ↔ projects is MANY-TO-MANY (a goal can advance
            // several projects; a project can serve several goals) — a
            // junction replaces the single intents.project_id (its rows
            // migrate in). And a note can be the 1:1 PRIMARY (description)
            // note for a subject (a project entity id or a goal name):
            // notes_index.primary_for holds that subject.
            conn.execute_batch(
                "CREATE TABLE goal_projects (
                     goal_id TEXT NOT NULL,
                     project_id TEXT NOT NULL,
                     UNIQUE(goal_id, project_id)
                 );
                 INSERT OR IGNORE INTO goal_projects (goal_id, project_id)
                     SELECT id, project_id FROM intents WHERE project_id IS NOT NULL;
                 ALTER TABLE notes_index ADD COLUMN primary_for TEXT;
                 CREATE INDEX idx_notes_primary_for ON notes_index(primary_for);",
            )?;
        }
        if version < 30 {
            // v30: api_keys — scoped bearer tokens for third-party
            // integrations (HearthFS first). Only the SHA-256 of the
            // secret is stored; the plaintext is shown exactly once at
            // creation. Loopback dashboard access stays keyless unless
            // `api.require_keys` is set; NEW integration surfaces (the
            // discovery manifest) require a key ALWAYS.
            conn.execute_batch(
                "CREATE TABLE api_keys (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     key_hash TEXT NOT NULL UNIQUE,
                     scopes TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     created_by TEXT NOT NULL,
                     expires_at TEXT,
                     last_used_at TEXT,
                     revoked_at TEXT
                 );",
            )?;
        }
        if version < 31 {
            // v31: the auth layer for remote postures (deployment modes
            // doctrine, 2026-07-11). One admin user for now (argon2id
            // hash), DB-backed sessions (token stored hashed, like
            // api_keys). THE POSTURE RULE: auth is required iff a user
            // row exists — bootstrap creates the admin and the door
            // locks in the same gesture; no config flag to forget.
            conn.execute_batch(
                "CREATE TABLE users (
                     id TEXT PRIMARY KEY,
                     username TEXT NOT NULL UNIQUE,
                     password_hash TEXT NOT NULL,
                     created_at TEXT NOT NULL
                 );
                 CREATE TABLE sessions (
                     token_hash TEXT PRIMARY KEY,
                     user_id TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     expires_at TEXT NOT NULL
                 );",
            )?;
        }
        if version < 32 {
            // v32: account identity is an EMAIL, not a free-form
            // username (Jon, at the bootstrap prompt: "what is that
            // supposed to be?"). Also the natural join key for
            // a provisioner's trusted-issuer logins (provisioner accounts
            // are email-keyed). No install ever created a v31 user, so this
            // is a rename, not a data migration.
            conn.execute_batch("ALTER TABLE users RENAME COLUMN username TO email;")?;
        }
        if version < 33 {
            // v33: the network layer — grants govern what a connected
            // friend's brain may read. One row per friend (keyed by the
            // name THIS node gave their key); spheres is a JSON array of
            // scope labels ('private' is NEVER grantable — enforced in
            // store/network.rs, the brain_fs discipline); detail is
            // excerpts|full; revoke = timestamp; every network access is
            // recorded in mutations (transparency both ways).
            conn.execute_batch(
                "CREATE TABLE grants (
                     friend TEXT PRIMARY KEY,
                     spheres TEXT NOT NULL,
                     detail TEXT NOT NULL DEFAULT 'excerpts',
                     created_at TEXT NOT NULL,
                     expires_at TEXT,
                     revoked_at TEXT
                 );",
            )?;
        }
        if version < 34 {
            // v34: scope changes REPLICATE between a user's own peered
            // nodes (Jon reversed private-stays-home for self-owned
            // peers, 2026-07-11: a privacy relabel on one side must take
            // effect on both; the FRIEND boundary still never carries
            // private). scope_changed_at is the LWW timestamp every
            // scope-writing path stamps; sync exchanges stamped rows.
            conn.execute_batch("ALTER TABLE episodes ADD COLUMN scope_changed_at TEXT;")?;
        }
        if version < 35 {
            // v35: observability (Jon, 2026-07-12). syslog = structured
            // system events (startup/shutdown/version/sync/auth…);
            // health_points = health-check ticks and numeric samples
            // (cpu/mem/disk/reachability). Both are NODE-TAGGED
            // ('local'|'cloud') and replicate append-only between a
            // user's own peers, so either dashboard shows both nodes.
            // Operational telemetry, never episodes; pruned on write.
            conn.execute_batch(
                "CREATE TABLE syslog (
                     id TEXT PRIMARY KEY,
                     ts TEXT NOT NULL,
                     node TEXT NOT NULL,
                     level TEXT NOT NULL,
                     event TEXT NOT NULL,
                     message TEXT NOT NULL,
                     meta TEXT
                 );
                 CREATE INDEX idx_syslog_ts ON syslog(node, ts);
                 CREATE TABLE health_points (
                     ts TEXT NOT NULL,
                     node TEXT NOT NULL,
                     check_name TEXT NOT NULL,
                     ok INTEGER,
                     value REAL,
                     unit TEXT,
                     UNIQUE(node, ts, check_name)
                 );
                 CREATE INDEX idx_health_ts ON health_points(check_name, node, ts);",
            )?;
        }
        if version < 36 {
            // v36: wiki-links — [[Note Title]] in a note body links note
            // to note (the note_mentions pattern: derived, rebuilt from
            // the body on every save; an unknown title simply doesn't
            // link). Backlinks are the reverse read of the same table.
            // note_neighbors: the RESONANT lane of a note's connections
            // panel — nearest-neighbor notes from their settled
            // snapshots' existing chunk embeddings. Derived, recomputed
            // at idle (full replace), never on the query path.
            conn.execute_batch(
                "CREATE TABLE note_links (
                     note_id TEXT NOT NULL,
                     target_note_id TEXT NOT NULL,
                     PRIMARY KEY (note_id, target_note_id)
                 );
                 CREATE INDEX idx_note_links_target ON note_links(target_note_id);
                 CREATE TABLE note_neighbors (
                     note_id TEXT NOT NULL,
                     neighbor_note_id TEXT NOT NULL,
                     score REAL NOT NULL,
                     PRIMARY KEY (note_id, neighbor_note_id)
                 );
                 CREATE TABLE lint_findings (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,
                     title TEXT NOT NULL,
                     body TEXT NOT NULL,
                     refs TEXT NOT NULL DEFAULT '[]',
                     created_at TEXT NOT NULL,
                     resolved_at TEXT,
                     resolution TEXT
                 );",
            )?;
        }
        if version < 37 {
            // v37: the rename audit trail (item 14). Append-only log of
            // entity renames so dependencies AND the peer node reconcile
            // a rename instead of seeing a new entity. Carries the TYPE
            // and both names because entity ids differ across peers —
            // replay resolves by (type, from_name), the
            // relationships_by_name precedent.
            conn.execute_batch(
                "CREATE TABLE entity_renames (
                     id TEXT PRIMARY KEY,
                     entity_id TEXT NOT NULL,
                     entity_type TEXT NOT NULL,
                     from_name TEXT NOT NULL,
                     to_name TEXT NOT NULL,
                     actor TEXT NOT NULL,
                     at TEXT NOT NULL
                 );
                 CREATE INDEX idx_entity_renames_at ON entity_renames(at);",
            )?;
        }
        if version < 38 {
            // v38: the notification queue (design locked 2026-07-16).
            // Hints, never data; UPSERT by (origin, dedupe_key) so a
            // renewal countdown updates one row instead of stacking.
            conn.execute_batch(
                "CREATE TABLE notifications (
                     id TEXT PRIMARY KEY,
                     ts TEXT NOT NULL,
                     severity TEXT NOT NULL DEFAULT 'info',
                     origin TEXT NOT NULL,
                     title TEXT NOT NULL,
                     body TEXT NOT NULL DEFAULT '',
                     link TEXT,
                     link_label TEXT,
                     dedupe_key TEXT,
                     read_at TEXT,
                     dismissed_at TEXT
                 );
                 CREATE UNIQUE INDEX idx_notifications_dedupe
                     ON notifications(origin, dedupe_key)
                     WHERE dedupe_key IS NOT NULL;
                 CREATE INDEX idx_notifications_ts ON notifications(ts);",
            )?;
        }
        if version < 39 {
            // v39: the extraction-verdict ledger (design locked
            // 2026-07-17) — the unrepeatable LLM decision per episode,
            // tier-stamped, superseded in place. Links regenerate from
            // verdicts on every node; the ledger is what replicates.
            conn.execute_batch(
                "CREATE TABLE extraction_verdicts (
                     episode_id TEXT PRIMARY KEY,
                     entities TEXT NOT NULL DEFAULT '[]',
                     tier TEXT NOT NULL,
                     model TEXT NOT NULL DEFAULT '',
                     ts TEXT NOT NULL
                 );
                 CREATE INDEX idx_extraction_verdicts_ts ON extraction_verdicts(ts);",
            )?;
        }
        if version < 40 {
            // v40: backlog partial indexes (2026-07-19) — the idle-pass
            // candidate queries (scope classification, extraction,
            // embedding backfill/coverage) full-scanned episodes/chunks
            // per call; on a freshly-synced 48k-episode tenant each call
            // read the whole 1.5GB db under the store lock and the node
            // starved. Each index's WHERE matches its query verbatim
            // (the partial-index implication rule — don't reword one
            // without the other).
            conn.execute_batch(
                "CREATE INDEX idx_episodes_scope_backlog
                     ON episodes(COALESCE(event_time, ingest_time) DESC)
                     WHERE scope_classified = 0 AND scope != 'private'
                       AND source LIKE 'chatlog-%';
                 CREATE INDEX idx_episodes_extraction_backlog
                     ON episodes(source, COALESCE(event_time, ingest_time) DESC)
                     WHERE extracted = 0 AND scope != 'private';
                 CREATE INDEX idx_chunks_unembedded ON chunks(id)
                     WHERE embedding IS NULL;
                 CREATE INDEX idx_chunks_embedded ON chunks(id)
                     WHERE embedding IS NOT NULL;",
            )?;
        }
        if version < 41 {
            // v41: the private-id set index (2026-07-19) — vault guards
            // rewritten from correlated NOT EXISTS to
            // `episode_id NOT IN (SELECT id FROM episodes WHERE scope =
            // 'private')` (top_entities, dossier count). The subquery
            // reads ONLY this covering partial index; without it, each
            // guard probed the whole episodes table per outer row and a
            // /v1/stats call held the store lock 36s+ on the tenant.
            // WHERE matches the query verbatim (the v40 rule).
            conn.execute_batch(
                "CREATE INDEX idx_episodes_private_id ON episodes(id)
                     WHERE scope = 'private';",
            )?;
        }
        if version < 42 {
            // v42: the plugin registry + plugin KV (docs/plugins.md).
            // `plugins` = installed-on-this-node list (manifest, GRANTED
            // scopes, PAT binding, enabled). `plugin_kv` = daemon-mediated
            // storage (law #4 — plugins never open the db or files
            // themselves); updated_at is the peering-sync watermark.
            conn.execute_batch(
                "CREATE TABLE plugins (
                     name TEXT PRIMARY KEY,
                     version TEXT NOT NULL,
                     manifest TEXT NOT NULL,
                     granted_scopes TEXT NOT NULL DEFAULT '[]',
                     api_key_id TEXT NOT NULL,
                     sync TEXT NOT NULL DEFAULT 'local-only',
                     enabled INTEGER NOT NULL DEFAULT 1,
                     installed_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE plugin_kv (
                     plugin TEXT NOT NULL,
                     key TEXT NOT NULL,
                     value TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     PRIMARY KEY (plugin, key)
                 );
                 CREATE INDEX idx_plugin_kv_updated
                     ON plugin_kv(updated_at);",
            )?;
        }
        if version < 43 {
            // v43: the operational journal — an append-only, content-bearing
            // ledger of every create/change/delete to operational rows
            // (tasks first, then notes/goals/self-model/privacy). Unlike the
            // `mutations` breadcrumb log, `post_image` carries the WHOLE row,
            // so operational state is reconstructable and a lost/edited/
            // purged task can be restored.
            conn.execute_batch(
                "CREATE TABLE op_journal (
                     seq INTEGER PRIMARY KEY,
                     entry_id TEXT UNIQUE,
                     entity_kind TEXT NOT NULL,
                     entity_id TEXT NOT NULL,
                     op TEXT NOT NULL,            -- create | update | delete
                     post_image TEXT,            -- full row JSON (present even on delete = tombstone content)
                     actor TEXT NOT NULL,
                     ts TEXT NOT NULL
                 );
                 CREATE INDEX idx_op_journal_entity
                     ON op_journal(entity_kind, entity_id, ts);
                 CREATE INDEX idx_op_journal_seq ON op_journal(seq);",
            )?;
        }
        if version < 44 {
            // v44: durable, idempotent store for LIVE HealthKit samples
            // streamed from the iOS app (POST /v1/ingest/health). The
            // export.xml `health.vidx.sqlite` sidecar stays ephemeral +
            // rebuildable; THIS is the authoritative store for
            // device-streamed data — there is no export.xml to rebuild it
            // from — which the day-finalize pass aggregates into
            // `health_day` episodes via the SAME apple_health::DayTable
            // the export path uses. uuid PRIMARY KEY = HKSample.uuid, so
            // re-streamed batches INSERT OR IGNORE to a no-op.
            // See hearthloom-ios docs/server-implementation-spec.md.
            conn.execute_batch(
                "CREATE TABLE health_sample (
                     uuid              TEXT PRIMARY KEY,
                     metric            TEXT NOT NULL,
                     value             REAL,
                     unit              TEXT,
                     category          TEXT,
                     source            TEXT NOT NULL,
                     start_utc         TEXT NOT NULL,
                     end_utc           TEXT NOT NULL,
                     tz_offset_minutes INTEGER NOT NULL,
                     day               TEXT NOT NULL,
                     ingest_time       TEXT NOT NULL
                 );
                 CREATE INDEX idx_health_sample_day ON health_sample(day);
                 CREATE INDEX idx_health_sample_metric_day
                     ON health_sample(metric, day);",
            )?;
        }
        if version < 45 {
            // v45: index episodes.fts_rowid. The v12 pointer made
            // `episodes → probe FTS by rowid` fast, but three queries
            // (network_search, brain_fs search, cascades' FTS leg) drive
            // the join the OTHER way — `FROM episode_fts MATCH … JOIN
            // episodes ON e.fts_rowid = f.rowid` — and without this
            // index every FTS match probed episodes with a full scan:
            // quadratic on common tokens. A friend-connect probe
            // (q=hello) ground a hosted tenant into a full wedge on
            // 2026-07-28. With the index both join directions are
            // point probes.
            conn.execute_batch("CREATE INDEX idx_episodes_fts_rowid ON episodes(fts_rowid);")?;
        }
        if version < 46 {
            // v46: granular friend sharing (design log 2026-07-28).
            // grants.sharing — a JSON sharing descriptor: tri-state class
            //   map (episodes/tasks/notes/relationships/profile: "on"/"off",
            //   absent = inherit), optional spheres/detail overrides, and
            //   the completed_tasks / evidence_relationships flags. The
            //   reserved row friend='__default__' holds the TEMPLATE every
            //   connection inherits; per-friend rows override per key.
            //   Existing friend rows are FROZEN to their current behavior
            //   (episodes-only with their explicit spheres/detail) so the
            //   migration changes nothing observable.
            // shared_items — explicit per-item, per-friend shares (the
            //   union leg: an item share grants access even when the
            //   class is categorically off). created_at is the LWW clock
            //   (rides the operational mirror + journal like tasks).
            conn.execute_batch(
                "ALTER TABLE grants ADD COLUMN sharing TEXT;
                 UPDATE grants SET sharing = json_object(
                     'classes', json_object('episodes','on'),
                     'spheres', json(spheres),
                     'detail', detail)
                 WHERE sharing IS NULL;
                 INSERT OR IGNORE INTO grants
                     (friend, spheres, detail, created_at, sharing)
                 VALUES ('__default__', '[]', 'excerpts', datetime('now'),
                     json_object('classes',
                         json_object('episodes','on','profile','on'),
                         'spheres', json_array(),
                         'detail', 'excerpts'));
                 CREATE TABLE shared_items (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,          -- task | note | relationship
                     item_id TEXT NOT NULL,
                     friend TEXT NOT NULL,
                     collaborate INTEGER NOT NULL DEFAULT 0,
                     expires_at TEXT,
                     created_at TEXT NOT NULL,
                     actor TEXT NOT NULL,
                     UNIQUE(kind, item_id, friend)
                 );
                 CREATE INDEX idx_shared_items_friend ON shared_items(friend);
                 CREATE INDEX idx_shared_items_item ON shared_items(kind, item_id);",
            )?;
        }
        if version < 47 {
            // v47: photo-location union + episode SUPERSESSION
            // (design log 2026-07-28, CLAUDE.md "the supersession
            // pattern"). photo_point is the durable per-photo store both
            // the Mac Photos.sqlite scan and the iOS geotag stream feed —
            // keyed on <unix-capture-secs>|<filename>, the identity
            // visible to BOTH sources, so they UNION instead of racing.
            // photo_day records what each minted photos#DAY episode
            // contains (count + keys hash) so the finalize pass re-mints
            // ONLY when the union strictly grows. episodes.superseded_by
            // is LIFECYCLE METADATA (the scope-correction precedent —
            // content itself stays append-only): a fuller re-mint under
            // the revisioned ref photos#DAY#r<n> marks prior revisions
            // superseded; guarded read surfaces exclude them.
            conn.execute_batch(
                "CREATE TABLE photo_point (
                     key TEXT PRIMARY KEY,
                     filename TEXT NOT NULL,
                     at_unix INTEGER NOT NULL,
                     tz_offset_minutes INTEGER,
                     lat REAL,
                     lon REAL,
                     place TEXT,
                     device TEXT NOT NULL DEFAULT '',
                     day TEXT NOT NULL,
                     ingest_time TEXT NOT NULL
                 );
                 CREATE INDEX idx_photo_point_day ON photo_point(day);
                 CREATE TABLE photo_day (
                     day TEXT PRIMARY KEY,
                     count INTEGER NOT NULL,
                     keys_hash TEXT NOT NULL,
                     episode_id TEXT,
                     revision INTEGER NOT NULL DEFAULT 1,
                     minted_at TEXT NOT NULL
                 );
                 ALTER TABLE episodes ADD COLUMN superseded_by TEXT;
                 -- grants sync between a user's own peers (LWW): edits on
                 -- either node reach the other; keys stay node-local.
                 ALTER TABLE grants ADD COLUMN updated_at TEXT;
                 UPDATE grants SET updated_at = created_at WHERE updated_at IS NULL;
                 CREATE INDEX idx_episodes_superseded ON episodes(superseded_by)
                     WHERE superseded_by IS NOT NULL;",
            )?;
        }
        if version < 48 {
            // v48: ingest_log — append-only audit trail of accepted raw
            // device batches (/v1/ingest/health, /v1/ingest/photos). The
            // iOS companion's top-to-bottom verification surface: raw
            // samples land in health_sample/photo_point but don't become
            // episodes until the daily finalize, so without this there is
            // NO read path confirming the phone's stream actually lands.
            // Plain rowid PK (no AUTOINCREMENT → no sqlite_sequence to
            // classify); rows are never deleted, so seq-DESC paging is
            // stable.
            conn.execute_batch(
                "CREATE TABLE ingest_log (
                     seq INTEGER PRIMARY KEY,
                     ts TEXT NOT NULL,
                     actor TEXT NOT NULL,
                     source TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     accepted_count INTEGER NOT NULL,
                     ref TEXT
                 );",
            )?;
        }
        if version < 49 {
            // v49: vec_chunks — the sqlite-vec ANN index over chunk
            // embeddings (rowid = chunks.rowid, cosine so distance maps
            // 1:1 onto the similarity brute-force search reports).
            // Derived and rebuildable: dual-written by
            // set_chunk_embedding, backfilled by consolidation; the
            // brute-force scan over chunks.embedding stays as fallback
            // until coverage is complete (vectors.rs).
            conn.execute_batch(
                "CREATE VIRTUAL TABLE vec_chunks USING vec0(
                     embedding float[384] distance_metric=cosine
                 );",
            )?;
        }
        if version < 50 {
            // v50: llm_usage — the token-accounting ledger. One
            // append-only row per LLM API call (Ask rounds AND every
            // consolidation pass), written by the daemon's llm::call
            // wrapper. Tokens are the stored truth; dollar cost is
            // computed at read time from provider::pricing_for.
            // Node-tagged and peer-synced via the telemetry-leg
            // pattern so either dashboard shows both nodes' spend.
            conn.execute_batch(
                "CREATE TABLE llm_usage (
                     id TEXT PRIMARY KEY,
                     ts TEXT NOT NULL,
                     node TEXT NOT NULL,
                     purpose TEXT NOT NULL,
                     ref_id TEXT,
                     provider TEXT NOT NULL,
                     model TEXT NOT NULL,
                     tier TEXT NOT NULL,
                     input_tokens INTEGER NOT NULL DEFAULT 0,
                     output_tokens INTEGER NOT NULL DEFAULT 0,
                     cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                     cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                     latency_ms INTEGER NOT NULL DEFAULT 0,
                     status TEXT NOT NULL DEFAULT 'ok'
                 );
                 CREATE INDEX idx_llm_usage_ts ON llm_usage(ts DESC);
                 CREATE INDEX idx_llm_usage_ref ON llm_usage(ref_id);",
            )?;
        }
        if version < 51 {
            // v51: the iOS device-feed wave.
            //
            // location_observation — THE unified location layer: every
            // geolocated signal from any source (photo geotags, CLVisit
            // dwells, calendar venues, scans, a Google-timeline import
            // later) lands here as one row keyed UNIQUE(source,
            // source_ref) — per-source idempotent, like health_sample.
            // The visits_finalize pass clusters ACROSS sources into
            // canonical `visit` episodes, so redundancy (photo + GPS +
            // calendar describing the same place/time) collapses at
            // cluster time, never by trusting client keys. Existing
            // photo points backfill in; photos_add_points dual-writes
            // going forward. The Atlas location_points index stays a
            // derived read-surface — primary observations live HERE.
            //
            // visit_day — the minted ledger (photo_day precedent): what
            // each day's visit episodes were clustered from (obs count +
            // keys hash), so the pass re-mints ONLY when a day's
            // observation set strictly grows (the superset guard).
            //
            // contact_card — the device address book, the identity
            // backbone: latest card per contact key, applied into Person
            // entities attribute-first (email/phone owns the Person).
            // Mutable directory rows (LWW by updated_at across peers);
            // card changes re-mint the contact episode under #r<n>.
            //
            // device_state — the generic attention/presence interval
            // stream (Jon 2026-08-16: harmonized with the hpresence
            // ember's model rather than an iOS-only focus table).
            // source='ios-focus' feeds it first; a future hpresence
            // release can post coalesced app/idle spans into the same
            // stream. Append-only, idempotent by (source, key).
            conn.execute_batch(
                "CREATE TABLE location_observation (
                     id TEXT PRIMARY KEY,
                     source TEXT NOT NULL,
                     source_ref TEXT NOT NULL,
                     lat REAL NOT NULL,
                     lon REAL NOT NULL,
                     accuracy_m REAL,
                     t_start TEXT NOT NULL,
                     t_end TEXT,
                     tz_offset_minutes INTEGER NOT NULL DEFAULT 0,
                     place TEXT,
                     day TEXT NOT NULL,
                     actor TEXT NOT NULL DEFAULT '',
                     ingest_time TEXT NOT NULL,
                     UNIQUE(source, source_ref)
                 );
                 CREATE INDEX idx_location_observation_day
                     ON location_observation(day);
                 CREATE INDEX idx_location_observation_t
                     ON location_observation(t_start);
                 CREATE TABLE visit_day (
                     day TEXT PRIMARY KEY,
                     obs_count INTEGER NOT NULL,
                     keys_hash TEXT NOT NULL,
                     revision INTEGER NOT NULL DEFAULT 1,
                     minted_at TEXT NOT NULL
                 );
                 CREATE TABLE contact_card (
                     key TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     emails TEXT NOT NULL DEFAULT '[]',
                     phones TEXT NOT NULL DEFAULT '[]',
                     org TEXT,
                     birthday TEXT,
                     postal TEXT NOT NULL DEFAULT '[]',
                     content_hash TEXT NOT NULL,
                     revision INTEGER NOT NULL DEFAULT 1,
                     applied INTEGER NOT NULL DEFAULT 0,
                     device TEXT NOT NULL DEFAULT '',
                     updated_at TEXT NOT NULL,
                     ingest_time TEXT NOT NULL
                 );
                 CREATE TABLE device_state (
                     source TEXT NOT NULL,
                     key TEXT NOT NULL,
                     state TEXT NOT NULL,
                     t_start TEXT NOT NULL,
                     t_end TEXT,
                     device TEXT NOT NULL DEFAULT '',
                     ingest_time TEXT NOT NULL,
                     PRIMARY KEY (source, key)
                 );
                 CREATE INDEX idx_device_state_t ON device_state(t_start);
                 -- Backfill: existing geotagged photo points become
                 -- observations (id = hash-free deterministic key form —
                 -- 'photos' + the photo key both nodes already share).
                 INSERT OR IGNORE INTO location_observation
                     (id, source, source_ref, lat, lon, accuracy_m,
                      t_start, t_end, tz_offset_minutes, place, day,
                      actor, ingest_time)
                 SELECT 'photos|' || key, 'photos', key, lat, lon, NULL,
                        strftime('%Y-%m-%dT%H:%M:%SZ', at_unix, 'unixepoch'),
                        NULL, COALESCE(tz_offset_minutes, 0), place, day,
                        'adapter:photos', ingest_time
                 FROM photo_point WHERE lat IS NOT NULL AND lon IS NOT NULL;",
            )?;
        }
        if version < 52 {
            // v52: SCOPED KEYS. `api_keys.grants` (JSON KeyGrants) turns a
            // key from blanket access into a default-deny route table
            // (store/api_keys.rs KeyGrants::permits); `key_requests` is
            // the ask-then-approve queue — an agent requests grants, a
            // human approves within the window, the minted secret waits
            // in `issued_secret` for ONE collection and is then erased.
            // Both are node-local like every key (secrets never sync) and
            // Excluded from the full export.
            conn.execute_batch(
                "ALTER TABLE api_keys ADD COLUMN grants TEXT;
                 CREATE TABLE key_requests (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     grants TEXT NOT NULL,
                     ttl_secs INTEGER,
                     poll_hash TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     status TEXT NOT NULL DEFAULT 'pending',
                     issued_secret TEXT,
                     decided_at TEXT
                 );",
            )?;
        }
        if version < 53 {
            // v53: `llm_usage.items` — how many things a run processed.
            // Runs of on-machine models (the embedder) are ledger rows
            // too, but they have no tokens to count: one row per run,
            // `items` = chunks embedded, model `local:<name>`, priced $0.
            // Rides the existing /v1/sync/llm_usage leg as an additive
            // field (an older peer ignores it; a missing one reads 0).
            conn.execute_batch(
                "ALTER TABLE llm_usage ADD COLUMN items INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 54 {
            // v54: FRIEND GROUPS (store/groups.rs). `friend_groups` — a
            // named set of this record's connections with its own sharing
            // descriptor; the roster is a JSON list so the row journals
            // and syncs whole (LWW by updated_at on the /v1/sync/sharing
            // leg; `deleted_at` is the tombstone). Item shares to a group
            // are `shared_items` rows whose friend is `group:<id>`.
            // `peer_groups` — what each friend's node says about the
            // groups THEY put this record in: a per-node cache, replaced
            // whole on fetch, never synced or exported.
            conn.execute_batch(
                "CREATE TABLE friend_groups (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     members TEXT NOT NULL DEFAULT '[]',
                     sharing TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     deleted_at TEXT
                 );
                 CREATE TABLE peer_groups (
                     friend TEXT NOT NULL,
                     group_id TEXT NOT NULL,
                     name TEXT NOT NULL,
                     members TEXT NOT NULL DEFAULT '[]',
                     updated_at TEXT,
                     fetched_at TEXT NOT NULL,
                     PRIMARY KEY (friend, group_id)
                 );",
            )?;
        }
        if version < 55 {
            // v55: AGENTS (store/agents.rs; the design log 2026-10-17 — Ask
            // may now ACT through an agent harness, under governance).
            // `ask_log.tainted` — why a turn read content the user did not
            // write (the outbound guard carries it across a conversation).
            // `agents` — configured bridges to harnesses; node-local (their
            // addresses and secrets belong to one machine; the secret
            // itself is in .env.sealed, only its NAME is here).
            // `governance` — the autonomy policy, one row 'global' plus one
            // per agent; synced (one posture across a user's nodes).
            // `agent_tasks` / `agent_approvals` — the work Ask hands off and
            // every decision on it; synced so either node can approve.
            conn.execute_batch(
                "ALTER TABLE ask_log ADD COLUMN tainted TEXT;
                 CREATE TABLE agents (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     harness TEXT NOT NULL,
                     config TEXT NOT NULL DEFAULT '{}',
                     secret_name TEXT,
                     key_id TEXT,
                     enabled INTEGER NOT NULL DEFAULT 1,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE governance (
                     id TEXT PRIMARY KEY,
                     policy TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE agent_tasks (
                     id TEXT PRIMARY KEY,
                     ask_id TEXT,
                     agent_id TEXT,
                     request TEXT NOT NULL,
                     brief TEXT NOT NULL,
                     classes TEXT NOT NULL DEFAULT '[]',
                     tainted TEXT,
                     sensitive INTEGER NOT NULL DEFAULT 0,
                     status TEXT NOT NULL,
                     result TEXT,
                     error TEXT,
                     node TEXT,
                     actions INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     started_at TEXT,
                     finished_at TEXT
                 );
                 CREATE INDEX idx_agent_tasks_status ON agent_tasks(status, updated_at);
                 CREATE TABLE agent_approvals (
                     id TEXT PRIMARY KEY,
                     task_id TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     class TEXT,
                     summary TEXT NOT NULL,
                     detail TEXT,
                     status TEXT NOT NULL DEFAULT 'pending',
                     decided_by TEXT,
                     decided_at TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_agent_approvals_task ON agent_approvals(task_id);
                 CREATE INDEX idx_agent_approvals_status ON agent_approvals(status);",
            )?;
        }
        if version < 56 {
            // v56: the AGENT DIRECTORY (multi-node M2). Every node lists
            // the agents it hosts here — name, harness, which node, on/off;
            // never configuration or secrets — and the list syncs, so any
            // node's Ask can hand work to an agent on another machine and
            // its card can say where that agent runs. A node only writes
            // rows for its OWN agents; `removed` is the tombstone (an agent
            // deleted or moved away).
            conn.execute_batch(
                "CREATE TABLE agent_directory (
                     agent_id TEXT PRIMARY KEY,
                     node_id TEXT NOT NULL,
                     node_name TEXT NOT NULL,
                     name TEXT NOT NULL,
                     harness TEXT NOT NULL,
                     enabled INTEGER NOT NULL DEFAULT 1,
                     removed INTEGER NOT NULL DEFAULT 0,
                     updated_at TEXT NOT NULL
                 );",
            )?;
        }
        if version < 57 {
            // v57: RELAY STAMPS (multi-node M4). Timestamp-cursor sync legs
            // exported by the SENDER's stamps, so a row relayed through a
            // hub kept an older stamp than a third node's cursor and was
            // never forwarded. Each such table gets `synced_at` — when THIS
            // node last wrote or received the row, millisecond UTC — kept
            // by triggers so local writes and peer applies both restamp it.
            // Exports page by it; last-writer-wins still uses the true
            // stamps. Backfilled from the old cursor column so the cursors
            // peers already hold stay valid.
            for (table, stamp) in RELAY_STAMPED {
                conn.execute_batch(&relay_stamp_sql(table, "synced_at", stamp, ""))?;
            }
            // episodes: only scope changes travel on the scope leg
            conn.execute_batch(&relay_stamp_sql(
                "episodes",
                "scope_synced_at",
                "scope_changed_at",
                "OF scope",
            ))?;
        }
        if version < 58 {
            // v58: NODES (multi-node M6/M7). Every node publishes one row
            // about itself — name, kind, roles, version, last seen — and the
            // list syncs, so the Peering page shows all of a person's
            // machines and the "thinking" lease can see who is alive.
            conn.execute_batch(
                "CREATE TABLE nodes (
                     node_id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     roles TEXT NOT NULL DEFAULT '{}',
                     version TEXT,
                     last_seen TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );",
            )?;
            conn.execute_batch(&relay_stamp_sql("nodes", "synced_at", "updated_at", ""))?;
        }
        if version < 59 {
            // v59: REVERSIBLE RETIREMENT (D.12). A retirement takes a memory
            // — or a whole source — out of the record without deleting it:
            // the episode is marked `superseded_by = 'retired:<id>'` (so
            // every reader that honours supersession honours retirement),
            // and what it fed is switched off with the prior state saved.
            //   retirements      — the event (synced, LWW by updated_at):
            //                      what was retired, which summaries to
            //                      rewrite, and when it was undone.
            //   retirement_rows  — NODE-LOCAL undo record: every row this
            //                      node touched and its prior state. Local
            //                      because entity and edge ids are minted
            //                      per node; each node applies the event
            //                      itself and records what IT changed.
            //   summary_inputs   — what each digest / weekly review /
            //                      chapter read, recorded from now on so a
            //                      later retirement knows exactly which
            //                      summaries it touches (synced, union).
            //   entities.hidden_by, sources.retired_by — the retirement
            //                      that hid an entity that existed only
            //                      because of the retired memory / that
            //                      retired a whole source.
            // idx_edge_provenance_episode: retiring walks provenance by
            // episode (the UNIQUE index leads with edge_id).
            conn.execute_batch(
                "CREATE TABLE retirements (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,
                     target TEXT NOT NULL,
                     label TEXT NOT NULL DEFAULT '',
                     private INTEGER NOT NULL DEFAULT 0,
                     regenerate TEXT NOT NULL DEFAULT '[]',
                     reason TEXT NOT NULL DEFAULT '',
                     actor TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     undone_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE retirement_rows (
                     seq INTEGER PRIMARY KEY AUTOINCREMENT,
                     retirement_id TEXT NOT NULL,
                     tbl TEXT NOT NULL,
                     op TEXT NOT NULL,
                     row_key TEXT NOT NULL,
                     prior TEXT NOT NULL
                 );
                 CREATE INDEX idx_retirement_rows_rid ON retirement_rows(retirement_id, seq);
                 CREATE INDEX idx_retirement_rows_key ON retirement_rows(tbl, row_key);
                 CREATE TABLE summary_inputs (
                     summary_id TEXT NOT NULL,
                     episode_id TEXT NOT NULL,
                     ts TEXT NOT NULL,
                     UNIQUE(summary_id, episode_id)
                 );
                 CREATE INDEX idx_summary_inputs_episode ON summary_inputs(episode_id);
                 ALTER TABLE entities ADD COLUMN hidden_by TEXT;
                 ALTER TABLE sources ADD COLUMN retired_by TEXT;
                 CREATE INDEX idx_edge_provenance_episode ON edge_provenance(episode_id);",
            )?;
            conn.execute_batch(&relay_stamp_sql(
                "retirements",
                "synced_at",
                "updated_at",
                "",
            ))?;
            conn.execute_batch(&relay_stamp_sql("summary_inputs", "synced_at", "ts", ""))?;
        }
        if version < 60 {
            // v60: THE MOVEMENT LAYER (Tesla ember, design log 2026-10-23).
            //   movement_observation — every source's spans of travel, with
            //     `subject`: 'me' (the phone) or 'vehicle:<ember>:<id>' (a
            //     car's own drive record). Append-only, UNIQUE(source,
            //     source_ref); synced on the telemetry-leg pattern.
            //   vehicle_profile — per-car attribution settings (synced LWW).
            //   trip_attribution — the Tend "were you in the car?" answers
            //     (synced LWW).
            //   trip_day — the reconciliation ledger: input fingerprint +
            //     minted ids + a dirty flag (node-local — each node
            //     reconciles the synced inputs itself).
            conn.execute_batch(
                "CREATE TABLE movement_observation (
                     id TEXT PRIMARY KEY,
                     source TEXT NOT NULL,
                     source_ref TEXT NOT NULL,
                     subject TEXT NOT NULL,
                     mode TEXT NOT NULL,
                     t_start TEXT NOT NULL,
                     t_end TEXT NOT NULL,
                     tz_offset_minutes INTEGER NOT NULL DEFAULT 0,
                     start_lat REAL, start_lon REAL, end_lat REAL, end_lon REAL,
                     start_place TEXT, end_place TEXT,
                     distance_m REAL,
                     attrs TEXT NOT NULL DEFAULT '{}',
                     day TEXT NOT NULL,
                     actor TEXT NOT NULL DEFAULT '',
                     ingest_time TEXT NOT NULL,
                     UNIQUE(source, source_ref)
                 );
                 CREATE INDEX idx_movement_observation_day ON movement_observation(day);
                 CREATE INDEX idx_movement_observation_subject ON movement_observation(subject, t_start);
                 CREATE TABLE vehicle_profile (
                     vehicle TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     descriptor TEXT NOT NULL DEFAULT '{}',
                     attribution TEXT NOT NULL DEFAULT 'phone',
                     aboard_driver TEXT NOT NULL DEFAULT 'me',
                     household TEXT NOT NULL DEFAULT '[]',
                     others_scope TEXT NOT NULL DEFAULT 'family',
                     ask INTEGER NOT NULL DEFAULT 1,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE trip_attribution (
                     key TEXT PRIMARY KEY,
                     vehicle TEXT NOT NULL,
                     day TEXT NOT NULL,
                     summary TEXT NOT NULL DEFAULT '',
                     status TEXT NOT NULL DEFAULT 'pending',
                     answer TEXT,
                     asked_at TEXT,
                     answered_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_trip_attribution_status ON trip_attribution(status);
                 CREATE TABLE trip_day (
                     day TEXT PRIMARY KEY,
                     obs_count INTEGER NOT NULL,
                     fingerprint TEXT NOT NULL,
                     minted TEXT NOT NULL DEFAULT '[]',
                     dirty INTEGER NOT NULL DEFAULT 0,
                     minted_at TEXT NOT NULL
                 );",
            )?;
            conn.execute_batch(&relay_stamp_sql(
                "movement_observation",
                "synced_at",
                "ingest_time",
                "",
            ))?;
            conn.execute_batch(&relay_stamp_sql(
                "vehicle_profile",
                "synced_at",
                "updated_at",
                "",
            ))?;
            conn.execute_batch(&relay_stamp_sql(
                "trip_attribution",
                "synced_at",
                "updated_at",
                "",
            ))?;
        }
        if version < 61 {
            // v61: PROVENANCE (0.5.78, design log 2026-11-03). Where each
            // episode first entered one of the owner's nodes and the route
            // it took to this one (store/provenance.rs) — it rides the
            // episodes leg, never its own. An agent task keeps everything
            // outside it read (`inputs`) and everything it wrote
            // (`outputs`). And text others wrote stops being the owner's
            // words: their `self` rows become `imported` (the same rule
            // `apply_batch` applies to every arrival from now on).
            conn.execute_batch(&format!(
                "CREATE TABLE episode_origin (
                     episode_id TEXT PRIMARY KEY,
                     writer TEXT,
                     session TEXT,
                     node TEXT,
                     at TEXT,
                     task TEXT,
                     accepted_by TEXT,
                     route TEXT NOT NULL DEFAULT '[]',
                     recorded_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_episode_origin_task ON episode_origin(task)
                     WHERE task IS NOT NULL;
                 ALTER TABLE agent_tasks ADD COLUMN inputs TEXT NOT NULL DEFAULT '[]';
                 ALTER TABLE agent_tasks ADD COLUMN outputs TEXT NOT NULL DEFAULT '[]';
                 UPDATE episodes SET trust = 'imported'
                     WHERE {}; /* all-episodes: a relabel covers retired rows too */",
                provenance::others_words_sql()
            ))?;
        }
        if version < 62 {
            // v62: goals carry `updated_at` (0.5.91). The mirror decides
            // last-writer-wins by it; without one it fell back to
            // `created_at`, so an edit never looked newer than the copy it
            // replaced. Every write to a goal's mirrored columns bumps it;
            // its node-local watch progress (last_seq, last_checked) never
            // does, and never mirrors.
            conn.execute_batch(
                "ALTER TABLE intents ADD COLUMN updated_at TEXT;
                 UPDATE intents SET updated_at = created_at;",
            )?;
        }
        if version < 63 {
            // v63: mail threads and the owner's mail rules (0.5.92, store/
            // mail.rs) — what is waiting on the owner. Threads and rules
            // mirror and are journaled; which message is in which thread
            // is the observing node's own index.
            conn.execute_batch(
                "CREATE TABLE mail_threads (
                     id TEXT PRIMARY KEY,
                     account TEXT NOT NULL DEFAULT '',
                     subject TEXT NOT NULL DEFAULT '',
                     last_from TEXT NOT NULL DEFAULT '',
                     last_from_me INTEGER NOT NULL DEFAULT 0,
                     last_message_id TEXT,
                     last_at TEXT,
                     message_count INTEGER NOT NULL DEFAULT 0,
                     snippet TEXT NOT NULL DEFAULT '',
                     state TEXT NOT NULL DEFAULT 'new',
                     why TEXT,
                     confidence REAL,
                     due_by TEXT,
                     rule_id TEXT,
                     scope TEXT NOT NULL DEFAULT 'personal',
                     triaged_at TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_mail_threads_state ON mail_threads(state, last_at);
                 CREATE TABLE mail_thread_messages (
                     message_id TEXT PRIMARY KEY,
                     thread_id TEXT NOT NULL
                 );
                 CREATE TABLE mail_rules (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,
                     pattern TEXT NOT NULL,
                     action TEXT NOT NULL,
                     note TEXT,
                     enabled INTEGER NOT NULL DEFAULT 1,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );",
            )?;
        }
        if version < 64 {
            // v64: embers watching the owner's mail (0.5.93, store/mail_watch.rs).
            // `mail_watches` (what each ember asked to see) and
            // `mail_ember_views` (how much of a message the owner lets each
            // ember see) mirror + journal like mail_rules, so the node that
            // watches Gmail knows every ember's watches and every node
            // shows an ember the same. `mail_matches` is the delivery
            // queue: filled where the mail is seen, carried to the other
            // nodes by its own leg (id-keyed, relay-stamped), read by the
            // ember with a cursor over this node's `seq`.
            conn.execute_batch(
                "CREATE TABLE mail_watches (
                     id TEXT PRIMARY KEY,
                     plugin TEXT NOT NULL,
                     name TEXT NOT NULL,
                     filter TEXT NOT NULL,
                     enabled INTEGER NOT NULL DEFAULT 1,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_mail_watches_plugin ON mail_watches(plugin);
                 CREATE TABLE mail_ember_views (
                     id TEXT PRIMARY KEY,
                     view TEXT NOT NULL,
                     chars INTEGER NOT NULL,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE mail_matches (
                     seq INTEGER PRIMARY KEY AUTOINCREMENT,
                     id TEXT NOT NULL UNIQUE,
                     plugin TEXT NOT NULL,
                     watch TEXT NOT NULL,
                     watch_name TEXT NOT NULL,
                     thread_id TEXT,
                     message_id TEXT NOT NULL,
                     sender TEXT NOT NULL DEFAULT '',
                     subject TEXT NOT NULL DEFAULT '',
                     date TEXT,
                     labels TEXT NOT NULL DEFAULT '',
                     class TEXT,
                     why TEXT,
                     text TEXT NOT NULL DEFAULT '',
                     created_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_mail_matches_plugin ON mail_matches(plugin, seq);",
            )?;
            // the relay stamp the sync leg pages by (not in RELAY_STAMPED:
            // that list is replayed by the v57 step, before this table exists)
            conn.execute_batch(&relay_stamp_sql(
                "mail_matches",
                "synced_at",
                "created_at",
                "",
            ))?;
        }
        if version < 65 {
            // v65: reply drafts (0.5.94, store/mail_draft.rs) — asked for on
            // any node, written where Gmail is watched, saved to the
            // mailbox's Drafts folder; mirrored + journaled.
            conn.execute_batch(
                "CREATE TABLE mail_drafts (
                     id TEXT PRIMARY KEY,
                     thread_id TEXT,
                     reply_to TEXT,
                     requested_by TEXT NOT NULL,
                     say TEXT,
                     reply_all INTEGER NOT NULL DEFAULT 0,
                     body TEXT,
                     placeholders TEXT NOT NULL DEFAULT '[]',
                     state TEXT NOT NULL,
                     error TEXT,
                     node TEXT,
                     folder TEXT,
                     draft_message_id TEXT,
                     recipients TEXT NOT NULL DEFAULT '[]',
                     subject TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_mail_drafts_thread ON mail_drafts(thread_id);
                 CREATE INDEX idx_mail_drafts_state ON mail_drafts(state, created_at);",
            )?;
        }
        if version < 66 {
            // v66: several mailboxes per node (0.5.98, daemon mailboxes.rs) —
            // a draft and an ember's match remember which mailbox they belong
            // to, so the node that watches it writes the draft. Additive;
            // "" = unknown (rows from before, or from an older peer).
            conn.execute_batch(
                "ALTER TABLE mail_drafts ADD COLUMN account TEXT NOT NULL DEFAULT '';
                 ALTER TABLE mail_matches ADD COLUMN account TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if version < 67 {
            // v67: the keys a photo point took the place of
            // (store/photo.rs). Earlier Mac scans keyed photos by the
            // library's own file name; the phone keys them by the original
            // name. A scan records each photo's earlier key here (whether
            // or not a point is stored under it) and moves a point stored
            // under it to the new key; the point's export carries every key
            // it replaced, so each peer drops its copies — and none stores
            // them again. One photo can have several earlier keys (two
            // Macs' libraries name it differently).
            conn.execute_batch(
                "CREATE TABLE photo_replaced (
                     key TEXT PRIMARY KEY,
                     by_key TEXT NOT NULL
                 );
                 CREATE INDEX idx_photo_replaced_by ON photo_replaced(by_key);",
            )?;
        }
        if version < 68 {
            // v68: "this source is mine" (store/owned.rs) — the parts of
            // sources others can write (a repository, a publication) the
            // owner says are theirs. Read when the taint checks run; stored
            // trust never changes. Owner-only; mirrored + journaled like
            // mail_rules. The id hashes (source, key), so every node that
            // adds the same entry makes the same row.
            conn.execute_batch(
                "CREATE TABLE owned_sources (
                     id TEXT PRIMARY KEY,
                     source TEXT NOT NULL,
                     key TEXT NOT NULL,
                     set_by TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );",
            )?;
        }
        if version < 69 {
            // v69: owner repairs (store/repair.rs) — a memory an earlier
            // version stored wrongly is replaced by a corrected copy the
            // owner asks for, written as `repair:owner` and recognised by
            // that recorded writer. `repairs` is the run (synced, LWW by
            // updated_at; its undo is a stamp); the partial index finds the
            // copies a run made.
            conn.execute_batch(
                "CREATE TABLE repairs (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,
                     replaced INTEGER NOT NULL DEFAULT 0,
                     added INTEGER NOT NULL DEFAULT 0,
                     actor TEXT NOT NULL,
                     node TEXT,
                     created_at TEXT NOT NULL,
                     undone_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_episode_origin_repair ON episode_origin(session)
                     WHERE writer = 'repair:owner';",
            )?;
            conn.execute_batch(&relay_stamp_sql("repairs", "synced_at", "updated_at", ""))?;
        }
        if version < 70 {
            // v70: the keys each message's memory can be stored under, in the
            // observing node's thread index (`MailSeen::memory_refs`, JSON;
            // NULL for rows recorded before) — triage looks a thread's
            // memories up by them before a model reads it, as `observe` does
            // (the import's key can differ from a MIME parser's Message-ID).
            conn.execute_batch("ALTER TABLE mail_thread_messages ADD COLUMN memory_refs TEXT;")?;
        }
        if version < 71 {
            // v71: the copies each owner repair run made, on any node — a
            // set every node unions (store/repair.rs). Two nodes that make
            // the same correction before they sync hold one copy (its id is
            // its content's) whose origin names a different run on each;
            // an undo of either run reaches it through this set. Synced
            // with each run on /v1/sync/repairs.
            conn.execute_batch(
                "CREATE TABLE repair_copies (
                     run TEXT NOT NULL,
                     episode_id TEXT NOT NULL,
                     PRIMARY KEY (run, episode_id)
                 );
                 CREATE INDEX idx_repair_copies_episode ON repair_copies(episode_id);
                 INSERT OR IGNORE INTO repair_copies (run, episode_id)
                     SELECT session, episode_id FROM episode_origin
                     WHERE writer = 'repair:owner' AND session IS NOT NULL;",
            )?;
        }
        if version < 72 {
            // v72: copies an undone owner repair run made that a later read
            // of this machine's files put back in view (store/growing.rs
            // `revive_undone_copy`) — a set every node unions, carried with
            // each run on /v1/sync/repairs. A copy in it counts as a read's,
            // not the undone run's, on every node.
            conn.execute_batch(
                "CREATE TABLE repair_revived (
                     episode_id TEXT PRIMARY KEY,
                     revived_at TEXT NOT NULL
                 );",
            )?;
        }
        if version < 73 {
            // v73: git commits and Substack posts are other people's words
            // too (`OTHERS_WORDS_SOURCES`; `apply_batch` stores every new
            // one `imported`): the rows an earlier build stored as `self`
            // become `imported`, as v61 did for the sources it knew. No
            // table changes, so an older build still opens it.
            conn.execute_batch(&format!(
                "UPDATE episodes SET trust = 'imported'
                     WHERE {}; /* all-episodes: a relabel covers retired rows too */",
                provenance::v73_relabel_sql()
            ))?;
        }
        if version <= 73 {
            // v73, agent tasks: indexes on when runs finished, and on the
            // runs that may have lasted more than a day by how many digits
            // long they were in whole days (7: unreadable, or a million days
            // or more) and when they finished — judging an owner's commit
            // (store/owned.rs `agent_run_between`) looks up only a run going
            // while it was made, never the whole task history
            // (`idx_agent_tasks_span`'s expression and condition are
            // `LONG_RUN_DURING`'s, word for word). It replaces
            // `idx_agent_tasks_long`, on when they finished alone, which an
            // earlier build of v73 made. And the harness each run started on
            // (`agent_tasks.harness`, kept by `start_agent_task_run`; NULL
            // for a run started before): whether Hearthloom stops a run that
            // was never closed is the run's, not its agent's setting now. An
            // added column an older build ignores. A v73 database an earlier
            // build of v73 made can lack any of these, so each is made when
            // it's missing.
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_agent_tasks_finished
                     ON agent_tasks(finished_at);
                 DROP INDEX IF EXISTS idx_agent_tasks_long;
                 CREATE INDEX IF NOT EXISTS idx_agent_tasks_span
                     ON agent_tasks(
                         IFNULL(min(length(CAST(julianday(finished_at) - julianday(started_at) AS INTEGER)), 7), 7),
                         finished_at)
                     WHERE started_at IS NOT NULL
                       AND IFNULL(julianday(finished_at) - julianday(started_at), 2) > 1;",
            )?;
            let has_harness: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('agent_tasks')
                 WHERE name = 'harness'",
                [],
                |r| r.get(0),
            )?;
            if !has_harness {
                conn.execute_batch("ALTER TABLE agent_tasks ADD COLUMN harness TEXT;")?;
            }
            // v73, owner repairs: when each run's copy was recorded here
            // (`repair_copies.recorded_at`, the relay stamp's clock) — the
            // repairs leg sends with a run only the copies recorded since the
            // peer's cursor, never its whole set again. Copies recorded
            // before take their run's stamp: a peer past it had them all.
            // An added column an older build ignores. Its index finds the
            // copies recorded within one page's stamps (`repairs_sync_export`
            // asks on every poll) without reading the whole set.
            let has_recorded_at: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('repair_copies')
                 WHERE name = 'recorded_at'",
                [],
                |r| r.get(0),
            )?;
            if !has_recorded_at {
                conn.execute_batch(
                    "ALTER TABLE repair_copies ADD COLUMN recorded_at TEXT;
                     UPDATE repair_copies SET recorded_at =
                         (SELECT synced_at FROM repairs WHERE repairs.id = repair_copies.run);",
                )?;
            }
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_repair_copies_recorded
                     ON repair_copies(recorded_at, run);",
            )?;
        }
        if version < 74 {
            // v74: agent CLEARANCE and content LABELS (store/clearance.rs).
            // `governance.clearance` — an agent's clearance (memory all |
            // compartments | none, the agents it may message, the boards it
            // may use), JSON beside its policy override; NULL = the default.
            // Synced and journaled with the policy row, but with a stamp of
            // its own, `governance.clearance_at`: a clearance change wins or
            // loses against another clearance change by its own time, never
            // by a policy edit's `updated_at`. `taint_labels` on
            // agent_tasks and ask_log — the labels of the outside text that
            // tainted it (JSON array), beside the reason string;
            // `agent_tasks.brief_limited` — why the brief Ask wrote was cut
            // back to the owner's own words (NULL = sent as written); and
            // `agent_tasks.brief_labels` — the labels of what the brief
            // carries, checked again against the agent's clearance right
            // before it is handed over ('[]' = not recorded: Ask's text).
            // `ask_log.asked_by` — who asked, as the server named it (a
            // person's `human:…`, or another key's `agent:key:…`); NULL =
            // recorded before, when `actor` was whatever the request said,
            // so that turn's question is never taken as the owner's words.
            // `idx_agents_key_id` — every request by a scoped key that
            // names no agent looks up whether an agent here reads with it
            // (`agent_holding_key`). Each column (and the index) is added
            // only when it's missing: a file an earlier build of this change
            // made (it numbered it v73) already has them, as does one
            // rewound to an earlier version and opened again.
            conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_agents_key_id ON agents(key_id);")?;
            add_missing_columns(
                &conn,
                &[
                    ("governance", "clearance", "TEXT"),
                    ("governance", "clearance_at", "TEXT"),
                    ("agent_tasks", "taint_labels", "TEXT NOT NULL DEFAULT '[]'"),
                    ("agent_tasks", "brief_limited", "TEXT"),
                    ("agent_tasks", "brief_labels", "TEXT NOT NULL DEFAULT '[]'"),
                    ("ask_log", "taint_labels", "TEXT"),
                    ("ask_log", "asked_by", "TEXT"),
                ],
            )?;
        }
        if version < 75 {
            // v75: agent CHARTERS and the fetch envelope (store/charters.rs).
            // `governance.charter` — an agent's charter (role, strengths,
            // monthly budget, the commands that count as reading, whether
            // Ask may use it), JSON beside its policy and clearance; NULL =
            // none, which Ask may not use. Synced and journaled with the
            // policy row, under a stamp of its own (v76, below).
            // `agent_tasks.preset` — the envelope a task runs
            // under (NULL = its agent's own, `fetch` = network as set, no
            // secrets, writes only in a scratch folder); `chain_from` — the
            // fetch task whose output this task takes as an input;
            // `output_labels` — the labels of what a task brought back (its
            // result, as data: outside text), checked before a chained task
            // is told it.
            //
            // Every agent this node HOSTS keeps Ask's reach (so nothing
            // changes silently where it runs); one made from now on starts
            // without it. Never an agent known here only from the synced
            // directory: when this node upgrades after its host, the agent
            // may have been made since the host had charters, and only the
            // host's own migration can tell. A row this adds carries the
            // oldest stamp there is, so it never overrules a newer word from
            // another node (LWW); a row already there keeps its policy stamp.
            //
            // Each column is added only when it's missing, and Ask's reach
            // is handed out only by the open that adds `governance.charter`:
            // a file an earlier build of this change made (it numbered it
            // v74) already has the columns, and an agent made there since
            // started without Ask — switching it on now would widen, unasked,
            // what Ask may hand work to.
            let had_charter: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('governance')
                 WHERE name = 'charter'",
                [],
                |r| r.get(0),
            )?;
            add_missing_columns(
                &conn,
                &[
                    ("governance", "charter", "TEXT"),
                    ("agent_tasks", "preset", "TEXT"),
                    ("agent_tasks", "chain_from", "TEXT"),
                    ("agent_tasks", "output_labels", "TEXT NOT NULL DEFAULT '[]'"),
                ],
            )?;
            if !had_charter {
                conn.execute_batch(
                    "UPDATE governance SET charter = '{\"ask_may_use\":true}'
                      WHERE charter IS NULL AND id != 'global'
                        AND id IN (SELECT id FROM agents);
                     INSERT OR IGNORE INTO governance (id, policy, updated_at, charter)
                      SELECT id, '{}', '1970-01-01T00:00:00Z', '{\"ask_may_use\":true}'
                      FROM agents WHERE id != 'global';",
                )?;
            }
        }
        if version < 76 {
            // v76: `governance.charter_at` — a charter's own stamp (as the
            // clearance has `clearance_at`): a charter change wins or loses
            // against another charter change by its own time, never by a
            // policy edit's `updated_at`, and a charter change never moves
            // `updated_at` (store/charters.rs `charter_lww`). Added only
            // where it is missing: development builds stored the charters
            // with it (at v75, or at v74 as an earlier one numbered them).
            // A charter stored without one gets one: the default the v75
            // migration grandfathered carries the oldest stamp (it never
            // outranks a real setting), and one the owner set under an
            // earlier build — which moved `updated_at` with it — that time.
            let has_charter_at = conn
                .prepare("SELECT 1 FROM pragma_table_info('governance') WHERE name = 'charter_at'")?
                .exists([])?;
            if !has_charter_at {
                conn.execute_batch("ALTER TABLE governance ADD COLUMN charter_at TEXT;")?;
            }
            conn.execute(
                &format!(
                    "UPDATE governance SET charter_at = CASE
                         WHEN charter = '{{\"ask_may_use\":true}}' THEN ?1
                         WHEN updated_at GLOB '{shape}' THEN updated_at
                         ELSE ?1 END
                     WHERE charter IS NOT NULL AND charter_at IS NULL",
                    shape = charters::STAMP_GLOB
                ),
                [charters::OLDEST_STAMP],
            )?;
        }
        if version < 77 {
            // v77: A NEW AGENT STARTS WITH NO MEMORY. An agent with no
            // clearance stored now reads as `none` (it read as `all`), and
            // one made from now on has `none` stored when it is made
            // (store/clearance.rs `start_with_no_memory`). No column: every
            // agent this node HOSTS that has none stored keeps what it reads
            // today, now stored (`all`, or its legacy key areas as
            // compartments) under the oldest stamp, so it never outranks a
            // clearance the owner set elsewhere. Never an agent known here
            // only from the synced directory — the host's own migration
            // decides, as v75 did for "Ask may use".
            //
            // An earlier build of this change numbered it v76, so a file at
            // v76 may have had it already: every agent hosted then has a
            // clearance stored, and one moved here since without one reads
            // none — running it again would make that one `all`. Such a file
            // holds a clearance under the oldest stamp, which only this
            // change writes (`clearance::started_with_no_memory`); a file at
            // v76 without one, and every earlier one, has it run.
            if version < 76 || !clearance::started_with_no_memory(&conn)? {
                clearance::keep_hosted_agents_clearance(&conn)?;
            }
        }
        if version < 78 {
            // v78: STANDING ORDERS (store/orders.rs, daemon agents/orders.rs).
            // `orders` — work that keeps moving without the owner asking each
            // time: an agent, the owner's objective and what to report, a
            // schedule and/or a trigger, an optional procedure (a script at
            // the git commit the owner approved, run from that commit), and
            // an enabled flag; `host` — the node it runs on (where it was
            // last switched on, which must be where its agent lives), and
            // `resumed_at` — since when. Operational state: mirrored (LWW by
            // `updated_at`, which only the owner's edits and a move's pause
            // move — the scheduler never writes the row), journaled with
            // full post-images, deleted across nodes only by the journal's
            // tombstone. Each RUN is an agent task: `agent_tasks.order_id`
            // names the order and `order_slot` the run (`<kind>@<RFC 3339
            // UTC>`: scheduled@<the slot's time>, trigger@, now@, fix@,
            // inputs@). A run's task id is derived from the order, the kind
            // and the time, so a second firing of a slot makes no second
            // row; the scheduler reads its anchor (the last slot fired)
            // from these rows, which sync on the agents leg.
            // `order_consumed` — what each order's trigger runs were started
            // with (`episode:<id>` kept for good, `notice:<id>@<ts>` 90 days —
            // older notifications are never looked at).
            // Node-local by design: only the node hosting the order's agent
            // fires it, and a move carries it in the agent's bundle.
            // `agent_tasks.clearance_at` — which clearance of the agent the
            // run started under on the node that started it, its stamp and a
            // hash of its value (clearance.rs `clearance_identity`), set
            // when it starts: an agent's own reports count in its
            // compartments only from runs started under the clearance it
            // holds now (compartments.rs `with_own_reports`), whatever the
            // clocks say. `agent_tasks.order_gen` — the order's generation a
            // run was made in (`<host>@<resumed_at>`, read from the order in
            // the transaction that makes the run): a run starts, and counts
            // as open, only while the order is still in that generation —
            // never by comparing clocks, so a run its earlier host made never
            // starts on the node it moved to.
            //
            // Made only where missing (as v76's column): a build of this
            // change from before the renumbering stored all of it as v75,
            // and a later one numbered it v77.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS orders (
                     id TEXT PRIMARY KEY,
                     agent_id TEXT NOT NULL,
                     name TEXT NOT NULL,
                     objective TEXT NOT NULL,
                     report TEXT NOT NULL DEFAULT '',
                     schedule TEXT,
                     trigger TEXT,
                     procedure TEXT,
                     needs TEXT NOT NULL DEFAULT '[]',
                     enabled INTEGER NOT NULL DEFAULT 1,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     host TEXT,
                     resumed_at TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_orders_agent ON orders(agent_id);
                 CREATE TABLE IF NOT EXISTS order_consumed (
                     order_id TEXT NOT NULL,
                     item TEXT NOT NULL,
                     at TEXT NOT NULL,
                     PRIMARY KEY (order_id, item)
                 ) WITHOUT ROWID;",
            )?;
            for column in ["order_id", "order_slot", "clearance_at", "order_gen"] {
                let has = conn
                    .prepare("SELECT 1 FROM pragma_table_info('agent_tasks') WHERE name = ?1")?
                    .exists([column])?;
                if !has {
                    conn.execute_batch(&format!(
                        "ALTER TABLE agent_tasks ADD COLUMN {column} TEXT;"
                    ))?;
                }
            }
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_agent_tasks_order
                     ON agent_tasks(order_id, order_slot);",
            )?;
        }
        if version < 79 {
            // v79: COORDINATION (store/coordination.rs, daemon
            // agents/coordination.rs) — agents talk only through Hearthloom.
            // `agent_messages` — one message: a server-named sender (an
            // agent `agent:<id>`, the owner `owner`, a system origin
            // `system:<what>`), one recipient (an agent id or `owner`), a
            // thread, the body (bounded), the labels it carries, whether it
            // was sent, held for the owner's OK or refused (and why — every
            // refusal is recorded), when it was read and acknowledged, and
            // whether it settles its thread (the summary pass's flag). Its
            // own sync leg (/v1/sync/messages), LWW by `updated_at`, paged
            // by the relay stamp `synced_at`. `board_entries` — the entries
            // of a board (a note of kind `board`): each with its writer, so
            // the owner's stay the owner's words beside agents'; an entry, a
            // section's text (the newest live row of that name), or a post
            // proposed for the owner to make elsewhere. Mirrored and
            // journaled like the notes it belongs to. `notes_index.board` —
            // a board's name (what a clearance's `boards` names);
            // `notes_index.compartment` — the one compartment it belongs to.
            //
            // Made only where missing: a file whose `user_version` was put
            // back already has them.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS agent_messages (
                     id TEXT PRIMARY KEY,
                     thread TEXT NOT NULL,
                     sender TEXT NOT NULL,
                     sender_name TEXT NOT NULL DEFAULT '',
                     recipient TEXT NOT NULL,
                     recipient_name TEXT NOT NULL DEFAULT '',
                     body TEXT NOT NULL,
                     labels TEXT NOT NULL DEFAULT '[]',
                     status TEXT NOT NULL,
                     reason TEXT,
                     task_id TEXT,
                     settles INTEGER NOT NULL DEFAULT 0,
                     summary_episode TEXT,
                     sent_at TEXT NOT NULL,
                     read_at TEXT,
                     acked_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_agent_messages_recipient
                     ON agent_messages(recipient, status, sent_at);
                 CREATE INDEX IF NOT EXISTS idx_agent_messages_thread
                     ON agent_messages(thread);
                 CREATE TABLE IF NOT EXISTS board_entries (
                     id TEXT PRIMARY KEY,
                     board_id TEXT NOT NULL,
                     writer TEXT NOT NULL,
                     writer_name TEXT NOT NULL DEFAULT '',
                     kind TEXT NOT NULL,
                     section TEXT,
                     target TEXT,
                     body TEXT NOT NULL,
                     labels TEXT NOT NULL DEFAULT '[]',
                     status TEXT NOT NULL,
                     reason TEXT,
                     outcome TEXT,
                     task_id TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_board_entries_board
                     ON board_entries(board_id, created_at);",
            )?;
            add_missing_columns(
                &conn,
                &[
                    ("notes_index", "board", "TEXT"),
                    ("notes_index", "compartment", "TEXT"),
                ],
            )?;
            // the relay stamp the messages leg pages by (not in
            // RELAY_STAMPED: the v57 step replays that list before this
            // table exists — the mail_matches precedent)
            let stamped: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('agent_messages')
                 WHERE name = 'synced_at'",
                [],
                |r| r.get(0),
            )?;
            if !stamped {
                conn.execute_batch(&relay_stamp_sql(
                    "agent_messages",
                    "synced_at",
                    "updated_at",
                    "",
                ))?;
            }
        }
        if version < 80 {
            // v80: THE STOP SWITCH and the supervision views
            // (store/supervision.rs, daemon agents/supervision.rs).
            // `governance.stop` — whether the owner stopped the agent (JSON
            // `{"stopped", "why", "by"}`; NULL = never stopped), beside its
            // policy, clearance and charter on the same row: synced and
            // journaled with them, under a stamp of its own,
            // `governance.stop_at` (`supervision::stop_lww` — a policy
            // edit's `updated_at` never moves it, and a stop never touches
            // `updated_at`, so an older node's policy edit can't undo it).
            // `idx_agent_tasks_agent` — an agent's tasks by when they
            // finished: the roster's last report and an agent's spend
            // search it instead of reading every task, per agent.
            // `idx_agent_messages_status` — the messages held for the owner,
            // and an agent's unread ones. The threads settled and the board
            // entries waiting for the owner have theirs below.
            //
            // Each made only where missing: a file whose `user_version` was
            // put back already has them.
            add_missing_columns(
                &conn,
                &[
                    ("governance", "stop", "TEXT"),
                    ("governance", "stop_at", "TEXT"),
                ],
            )?;
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_agent_tasks_agent
                     ON agent_tasks(agent_id, finished_at);
                 CREATE INDEX IF NOT EXISTS idx_agent_messages_status
                     ON agent_messages(status, recipient, read_at);",
            )?;
        }
        if version <= 80 {
            // v80, the digest's pages (store/supervision.rs, whose queries
            // name these indexes and repeat their conditions word for word),
            // each a seek from where the last page stopped:
            // `idx_agent_messages_settled` — the threads settled since the
            // owner last looked, by thread within a second, so a second
            // holding more than a page is read a page at a time;
            // `idx_board_entries_waiting` — the entries held and the posts
            // proposed and not yet marked, in the order the digest pages
            // them, never every waiting entry again for each page. An
            // earlier build of v80 made the first on `sent_at` alone, or on
            // (sent_at, thread) (made again here when it lacks `moved_at`)
            // and, in place of the second, `idx_board_entries_status` on
            // (status, kind).
            //
            // `moved_at` on agent_tasks and agent_messages — when THIS node
            // saw a run finish or a message settle its thread, set by
            // trigger as the row enters that state, written here or synced
            // (store/supervision.rs `MOVED_AT_DDL`, with its index and
            // triggers): what moved is paged by it, never by the sending
            // node's event times, which a row synced late carries from
            // before the owner's last look. Node-local. Made only where
            // missing; the rows that moved before it are stamped once with
            // their own event times (as the digest read them until now),
            // leaving their relay stamps as they are — nothing is sent to
            // the peers again for it.
            let fresh: Vec<&str> = [("agent_tasks", "moved_at"), ("agent_messages", "moved_at")]
                .into_iter()
                .filter(|(table, column)| !has_column(&conn, table, column).unwrap_or(true))
                .map(|(table, _)| table)
                .collect();
            add_missing_columns(
                &conn,
                &[
                    ("agent_tasks", "moved_at", "TEXT"),
                    ("agent_messages", "moved_at", "TEXT"),
                ],
            )?;
            for table in fresh {
                let backfill = if table == "agent_tasks" {
                    "UPDATE agent_tasks SET moved_at = finished_at
                      WHERE status IN ('done', 'failed') AND finished_at IS NOT NULL"
                } else {
                    "UPDATE agent_messages SET moved_at = sent_at
                      WHERE settles = 1 AND status = 'sent'"
                };
                without_trigger(&conn, &format!("{table}_synced_at_upd"), backfill)?;
            }
            conn.execute_batch(supervision::MOVED_AT_DDL)?;
            let by_moved: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_index_info('idx_agent_messages_settled')
                 WHERE name = 'moved_at'",
                [],
                |r| r.get(0),
            )?;
            if !by_moved {
                conn.execute_batch(
                    "DROP INDEX IF EXISTS idx_agent_messages_settled;
                     CREATE INDEX idx_agent_messages_settled
                         ON agent_messages(moved_at, thread) WHERE settles = 1 AND status = 'sent';",
                )?;
            }
            conn.execute_batch(
                "DROP INDEX IF EXISTS idx_board_entries_status;
                 CREATE INDEX IF NOT EXISTS idx_board_entries_waiting
                     ON board_entries(created_at, id)
                     WHERE status = 'held'
                        OR (status = 'live' AND kind = 'proposal' AND outcome IS NULL);",
            )?;
        }
        if version < 81 {
            // v81: `agent_tasks.held_writes` — how many of the task's writes
            // (a message, a board entry) the server held for the owner's OK
            // (store/coordination.rs `count_held`, in the write's own
            // transaction): a count that only grows — the owner's decision
            // changes the write's status, never this — which the roster's
            // month counts as a run that put something to the owner
            // (`supervision::MONTH_RUNS`). Synced on the agents leg, merged
            // from both copies (the greater count). Made only where missing.
            // An earlier build of these changes noted held writes in the
            // task's `outputs` — what the run WROTE, as provenance shows it,
            // capped at 200 entries — so they are counted here and taken out
            // of it, its relay stamp left as it is (each node moves its own
            // copy; nothing is sent again for it).
            add_missing_columns(
                &conn,
                &[("agent_tasks", "held_writes", "INTEGER NOT NULL DEFAULT 0")],
            )?;
            without_trigger(
                &conn,
                "agent_tasks_synced_at_upd",
                supervision::MOVE_HELD_NOTES,
            )?;
        }
        if version < 82 {
            // v82 (0.5.102): agent recipes and acceptance checks
            // (store/checks.rs). `agent_tasks.recipe` — the recipe a task
            // was made from, `{id, title, digest}`; `agent_tasks.checks` —
            // its acceptance checks, frozen when it is made (the agents
            // leg keeps the first a node holds); `agent_tasks.check_results`
            // — their answers, which only fill in and are merged from both
            // copies (`checks::merge_results`); `orders.recipe` and
            // `orders.checks` — what each of an order's runs is made with
            // (the operational mirror carries every column). All NULL for
            // what was made before. Made only where missing.
            add_missing_columns(
                &conn,
                &[
                    ("agent_tasks", "recipe", "TEXT"),
                    ("agent_tasks", "checks", "TEXT"),
                    ("agent_tasks", "check_results", "TEXT"),
                    ("orders", "recipe", "TEXT"),
                    ("orders", "checks", "TEXT"),
                ],
            )?;
        }
        if version < 83 {
            // v83 (0.5.102): what an installed ember contributes besides a
            // program — recipes and skills, as text — each with its content
            // hash and whether the owner ADOPTED it at that hash (store
            // plugins.rs `ember_contributions`). Node-local, as the
            // `plugins` row it belongs to: an ember is installed per node,
            // and so is what it brings and what the owner let through. A
            // change of text is a new hash, which no adoption names.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS ember_contributions (
                     ember TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     item TEXT NOT NULL,
                     title TEXT NOT NULL,
                     digest TEXT NOT NULL,
                     body TEXT NOT NULL,
                     signed_by TEXT,
                     adopted_digest TEXT,
                     adopted_at TEXT,
                     adopted_agents TEXT NOT NULL DEFAULT '[]',
                     updated_at TEXT NOT NULL,
                     PRIMARY KEY (ember, kind, item)
                 );",
            )?;
        }
        if version < 84 {
            // v84: the node's OAuth authorization server for MCP clients
            // (store/oauth.rs, daemon oauth.rs). `oauth_clients` — one
            // pre-registered client per connection: its secret's hash, its
            // kind (chatgpt | claude | local | other — which fixes its
            // redirect addresses; `redirect_uri` is an `other` client's
            // one), the agent-bound API key it issues for; `oauth_tokens` —
            // access and refresh tokens by hash, with the family a refresh
            // chain shares (reuse of a replaced refresh token revokes it).
            // NODE-LOCAL, as api_keys and sessions: credentials never sync
            // (no leg lists them) and never export (TABLE_CLASSES), and raw
            // SQL never reads them (RAW_SQL_CLASSES).
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS oauth_clients (
                     client_id TEXT PRIMARY KEY,
                     secret_hash TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     redirect_uri TEXT,
                     key_id TEXT NOT NULL,
                     name TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     created_by TEXT NOT NULL,
                     revoked_at TEXT,
                     last_used_at TEXT
                 );
                 CREATE TABLE IF NOT EXISTS oauth_tokens (
                     token_hash TEXT PRIMARY KEY,
                     kind TEXT NOT NULL,
                     client_id TEXT NOT NULL,
                     key_id TEXT NOT NULL,
                     family_id TEXT NOT NULL,
                     scope TEXT NOT NULL,
                     resource TEXT,
                     expires_at TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     revoked_at TEXT,
                     replaced_by TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_oauth_tokens_family ON oauth_tokens(family_id);
                 CREATE INDEX IF NOT EXISTS idx_oauth_tokens_client ON oauth_tokens(client_id);
                 CREATE INDEX IF NOT EXISTS idx_oauth_tokens_expires ON oauth_tokens(expires_at);",
            )?;
        }
        if version < 85 {
            // v85: a to-do handed to an agent (store/tasks.rs, daemon
            // agents/handoff.rs). `tasks.handoff` — JSON `{to, at, ask_id,
            // job, state}`: who the owner gave it to (`ask` or an agent's
            // id), when, and the ask and agent task it became. NULL = never
            // given. Synced and journaled with the task's row.
            add_missing_columns(&conn, &[("tasks", "handoff", "TEXT")])?;
        }
        if version < 86 {
            // v86: `agent_todos` — a task an agent made (store/own_tasks.rs): who
            // for (itself, another agent, or `owner`: a proposal), its words
            // with the labels they carry, how deep in a chain it is, the
            // agent task it became and how it ended. Never a row of `tasks`,
            // the owner's list. Mirrored and journaled; a node without the
            // table skips it.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS agent_todos (
                     id TEXT PRIMARY KEY,
                     creator TEXT NOT NULL,
                     creator_name TEXT NOT NULL DEFAULT '',
                     assignee TEXT NOT NULL,
                     assignee_name TEXT NOT NULL DEFAULT '',
                     words TEXT NOT NULL,
                     done_when TEXT NOT NULL DEFAULT '',
                     labels TEXT NOT NULL DEFAULT '[]',
                     sensitive INTEGER NOT NULL DEFAULT 0,
                     made_in TEXT,
                     depth INTEGER NOT NULL DEFAULT 1,
                     node TEXT NOT NULL DEFAULT '',
                     job TEXT,
                     status TEXT NOT NULL,
                     closed_by TEXT,
                     result TEXT,
                     created_at TEXT NOT NULL,
                     started_at TEXT,
                     closed_at TEXT,
                     updated_at TEXT NOT NULL,
                     moved_at TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_agent_todos_creator
                     ON agent_todos(creator, created_at);
                 CREATE INDEX IF NOT EXISTS idx_agent_todos_status
                     ON agent_todos(status, closed_at);
                 CREATE INDEX IF NOT EXISTS idx_agent_todos_job ON agent_todos(job);",
            )?;
            // `moved_at`: when THIS node saw it end (node-local)
            conn.execute_batch(own_tasks::MOVED_AT_DDL)?;
        }
        if version < 87 {
            // v87: what an agent or connected app can see beside its memory
            // (store/sees.rs). `governance.sees` — JSON, kind → level —
            // under its own stamp, `sees_at`. NULL = never decided: every
            // kind off, as it was, until the owner says yes.
            add_missing_columns(
                &conn,
                &[
                    ("governance", "sees", "TEXT"),
                    ("governance", "sees_at", "TEXT"),
                ],
            )?;
        }
        if version < 88 {
            // v88: `agent_log` — what agents tell the owner, a line per
            // moment of their work, and `governance.comms`, how each is
            // asked to communicate, under its own stamp `comms_at`
            // (store/agent_log.rs). On a leg of its own, paged by a relay
            // stamp; a node without the table skips it.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS agent_log (
                     id TEXT PRIMARY KEY,
                     at TEXT NOT NULL,
                     agent TEXT NOT NULL,
                     agent_name TEXT NOT NULL DEFAULT '',
                     task TEXT,
                     todo TEXT,
                     moment TEXT NOT NULL,
                     about TEXT NOT NULL DEFAULT '',
                     text TEXT NOT NULL DEFAULT '',
                     labels TEXT NOT NULL DEFAULT '[]',
                     sensitive INTEGER NOT NULL DEFAULT 0,
                     delivery TEXT NOT NULL DEFAULT '[]',
                     thread TEXT NOT NULL DEFAULT '',
                     ref TEXT,
                     updated_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_agent_log_at ON agent_log(at);
                 CREATE INDEX IF NOT EXISTS idx_agent_log_agent ON agent_log(agent, at);",
            )?;
            // not in RELAY_STAMPED, as for `agent_messages` (v79)
            let stamped: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('agent_log') WHERE name = 'synced_at'",
                [],
                |r| r.get(0),
            )?;
            if !stamped {
                conn.execute_batch(&relay_stamp_sql("agent_log", "synced_at", "updated_at", ""))?;
            }
            add_missing_columns(
                &conn,
                &[
                    ("governance", "comms", "TEXT"),
                    ("governance", "comms_at", "TEXT"),
                    // was a message written while a run born of the vault
                    // was going? Decided when it is recorded; NULL (kept
                    // from before) counts as yes (`agent_log::log_message`)
                    ("agent_messages", "sensitive", "INTEGER"),
                    // why a report was filed in the vault when nothing in it
                    // is private (`REPORT_KEPT_FROM_AGENTS`)
                    ("agent_tasks", "report_kept", "TEXT"),
                ],
            )?;
        }
        if version < 89 {
            // v89: messaging channels and what became of each line in them
            // (store/channels.rs). On a leg of their own, paged by relay
            // stamps; a node without the tables skips it.
            conn.execute_batch(channels::DDL)?;
            for table in ["channels", "channel_outbox"] {
                let stamped: bool = conn.query_row(
                    "SELECT COUNT(*) > 0 FROM pragma_table_info(?1) WHERE name = 'synced_at'",
                    [table],
                    |r| r.get(0),
                )?;
                if !stamped {
                    conn.execute_batch(&relay_stamp_sql(table, "synced_at", "updated_at", ""))?;
                }
            }
        }
        if version < 90 {
            // v90: answering the owner in a messaging channel: the switch and
            // what an answer may look up (on the channel, off until turned
            // on), and which messages were taken as questions (this node's).
            add_missing_columns(&conn, channels::ASK_COLUMNS)?;
            conn.execute_batch(channels::ASK_DDL)?;
        }
        if version < 91 {
            // v91: what the owner told an agent, a row for each thing said
            // (store/guidance.rs). On the operational mirror; a node without
            // the table skips it, and gets all of it once it is updated.
            conn.execute_batch(guidance::DDL)?;
            // how much of it a run had in front of it (`AgentTaskRow.told`)
            add_missing_columns(&conn, &[("agent_tasks", "told", "TEXT")])?;
            // whose own place a question in a messaging channel was written
            // in, and what it did to what that agent was told
            add_missing_columns(&conn, channels::ASK_AGENT_COLUMNS)?;
        }
        if version < 92 {
            // v92: a task an agent made has a note beside its line, and may be
            // work it suggests for one of the owner's agents: `suggests`, the
            // agent's name as written, '' for none, NULL = no such thing. Work
            // that waited among the proposed memories is moved there. A goal's
            // note is filed under the goal's id, and no longer its name.
            add_missing_columns(
                &conn,
                &[
                    ("agent_todos", "suggests", "TEXT"),
                    ("agent_todos", "note", "TEXT NOT NULL DEFAULT ''"),
                ],
            )?;
            own_tasks::take_in_assignments(&conn)?;
            notes::repair_goal_notes(&conn, &Actor::new("system:migration"))?;
        }
        if version < SCHEMA_VERSION {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(Store {
            conn: FairMutex::new(conn),
            vault_unlocks: Mutex::new(std::collections::HashMap::new()),
            vec_ready: std::sync::atomic::AtomicBool::new(false),
            mail_held: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /* ————— the vault ————— */

    /// Record whether mail is held (see the `mail_held` field).
    pub fn set_mail_held(&self, held: bool) {
        self.mail_held
            .store(held, std::sync::atomic::Ordering::SeqCst);
    }

    /// Does the current read see no mail threads — mail is held and this
    /// viewer's vault is locked?
    pub(crate) fn mail_hidden(&self) -> bool {
        self.mail_held.load(std::sync::atomic::Ordering::SeqCst) && !self.private_visible()
    }

    /// Unlock private material for `minutes` (auto-relocks by deadline),
    /// for the CURRENT viewer only. With no viewer set (tests, tools) the
    /// viewer-less view unlocks; production reads never run as it.
    pub fn vault_unlock(&self, minutes: u64) {
        let now = std::time::Instant::now();
        let mut unlocks = self.vault_unlocks.lock().unwrap();
        unlocks.retain(|_, until| *until > now);
        unlocks.insert(
            current_viewer(),
            now + std::time::Duration::from_secs(minutes * 60),
        );
    }

    /// Lock the vault for the current viewer.
    pub fn vault_lock(&self) {
        self.vault_unlocks.lock().unwrap().remove(&current_viewer());
    }

    /// End a viewer's unlock from outside its requests (sign-out).
    pub fn vault_forget(&self, viewer: &str) {
        self.vault_unlocks.lock().unwrap().remove(viewer);
    }

    /// Consistent point-in-time copy of the live database (the export's
    /// restore artifact) — safe under WAL while the daemon keeps running.
    pub fn vacuum_into(&self, dest: &Path) -> Result<()> {
        let conn = self.lock();
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
        Ok(())
    }

    /// (locked, seconds_remaining) for the CURRENT viewer. Locked mode is
    /// the default state.
    pub fn vault_status(&self) -> (bool, u64) {
        let until = self
            .vault_unlocks
            .lock()
            .unwrap()
            .get(&current_viewer())
            .copied();
        match until {
            Some(deadline) => {
                let now = std::time::Instant::now();
                if deadline > now {
                    (false, (deadline - now).as_secs())
                } else {
                    (true, 0)
                }
            }
            None => (true, 0),
        }
    }

    /// May reads currently see `scope = 'private'` rows?
    pub(crate) fn private_visible(&self) -> bool {
        !self.vault_status().0
    }

    /// SQL tail for a relabel: a viewer whose vault is locked can't see a
    /// private row, so it can't take one out of the vault either — the
    /// row keeps its label (moving rows INTO private is always allowed).
    pub(crate) fn relabel_keeps_private(&self) -> &'static str {
        if self.private_visible() {
            ""
        } else {
            " AND scope != 'private'"
        }
    }

    /// SQL fragment excluding private rows while locked. `column` is the
    /// fully qualified scope column (e.g. "e.scope"); composes after an
    /// existing WHERE as an AND-clause. Under a compartment filter (an
    /// area-limited key, an agent's clearance — `compartments.rs`) it also
    /// narrows to the filter's life areas: a row that carries only an area
    /// is admitted by areas alone (so a source- or Project-only filter
    /// admits none — fail closed). Episode reads use `episode_guard`,
    /// which also knows sources and Projects.
    pub(crate) fn scope_guard(&self, column: &str) -> String {
        let mut clause = if self.private_visible() {
            String::new()
        } else {
            format!(" AND {column} != 'private'")
        };
        if let Some(filter) = compartments::current_compartments() {
            clause.push_str(&filter.scope_sql(column));
        }
        clause
    }

    /// SQL tail for a read of `notes_index` (columns prefixed `prefix`, ""
    /// or "n."): `scope_guard`, and — for a request by a key that isn't the
    /// owner's (`ReadScope::not_the_owner`) — no board (v79): an agent sees
    /// a board only through the board tool, as its clearance allows
    /// (`board_check`), never through the note routes. Every note reader
    /// that serves a request uses it.
    pub(crate) fn note_guard(&self, prefix: &str) -> String {
        let mut clause = self.scope_guard(&format!("{prefix}scope"));
        if boards_hidden() {
            clause.push_str(&format!(" AND {prefix}kind != 'board'"));
        }
        if notes_hidden() {
            clause.push_str(" AND 0");
        }
        clause
    }

    /// Is a row with this scope label hidden from the current read? The
    /// row-at-a-time twin of `scope_guard`, for checks made in Rust.
    pub(crate) fn scope_hidden(&self, scope: &str) -> bool {
        self.scope_hider()(scope)
    }

    /// `scope_hidden` resolved once, for loops over many rows.
    pub(crate) fn scope_hider(&self) -> impl Fn(&str) -> bool {
        let hide_private = !self.private_visible();
        let filter = compartments::current_compartments();
        move |scope: &str| {
            (hide_private && scope == "private")
                || filter.as_ref().is_some_and(|f| !f.admits_area(scope))
        }
    }

    /// Is a compartment filter narrowing reads on this thread?
    pub(crate) fn area_limited(&self) -> bool {
        compartments::current_compartments().is_some()
    }

    /// In-memory store for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub(crate) fn lock(&self) -> parking_lot::FairMutexGuard<'_, Connection> {
        self.conn.lock()
    }

    /// Change feed: mutations after `cursor`, oldest first.
    pub fn mutations_since(&self, cursor: i64, limit: usize) -> Result<Vec<MutationRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT seq, ts, actor, session_id, kind, payload
             FROM mutations WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![cursor, limit as i64], |row| {
            Ok(MutationRow {
                seq: row.get(0)?,
                ts: row.get(1)?,
                actor: row.get(2)?,
                session_id: row.get(3)?,
                kind: row.get(4)?,
                payload: serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or(JsonValue::Null),
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Execute a read-only SQL query (the RLM engine's `sql` handle).
    /// The prepared statement must be verifiably read-only; rows are
    /// capped. Returns (column names, rows as JSON values).
    pub fn read_query(
        &self,
        sql: &str,
        max_rows: usize,
    ) -> Result<(Vec<String>, Vec<Vec<JsonValue>>)> {
        self.read_query_guarded(sql, max_rows, false)
    }

    /// `read_query` with the private exclusion applied ALWAYS — vault
    /// open or not. For reads whose rows fan out to a model in bulk (the
    /// Ask engine's `map` handle): the cloud-pass rule, not the vault
    /// state, decides what leaves the machine there.
    pub fn read_query_public(
        &self,
        sql: &str,
        max_rows: usize,
    ) -> Result<(Vec<String>, Vec<Vec<JsonValue>>)> {
        self.read_query_guarded(sql, max_rows, true)
    }

    fn read_query_guarded(
        &self,
        sql: &str,
        max_rows: usize,
        always_exclude_private: bool,
    ) -> Result<(Vec<String>, Vec<Vec<JsonValue>>)> {
        let trimmed = sql.trim().trim_end_matches(';');
        if trimmed.contains(';') {
            return Err(anyhow::anyhow!("one statement at a time"));
        }
        // Vault enforcement for raw SQL: while locked, TEMP VIEWS shadow the
        // table names (SQLite resolves the temp schema first), filtering
        // private rows; `main.`-qualified names would bypass the shadowing,
        // so they are rejected outright, in every spelling SQLite reads
        // (`names_another_schema`) — a first check; the authorizer below is
        // the enforcement, and refuses such a read on its own. Views are
        // dropped before the lock guard releases — writers on this
        // connection never see them.
        if names_another_schema(trimmed) {
            return Err(anyhow::anyhow!(
                "schema-qualified table names and ATTACH are not allowed"
            ));
        }
        // The shadow views know the vault, not compartments — raw SQL is
        // never served under a compartment filter.
        if self.area_limited() {
            return Err(anyhow::anyhow!(
                "raw SQL is not available to an area-limited key"
            ));
        }
        let mut conn = self.lock();
        // a key that isn't the owner's never opens the vault, and sees no
        // board (`BOARDS_HIDDEN_SHADOW_VIEWS`)
        let hide_boards = boards_hidden();
        let locked = !self.private_visible() || hide_boards;
        let shadowed = always_exclude_private || locked;
        // while mail is held no thread is shown where private ones aren't
        let held = shadowed && self.mail_held.load(std::sync::atomic::Ordering::SeqCst);
        let mut batches = vec![if shadowed {
            VAULT_SHADOW_VIEWS
        } else {
            LIVE_SHADOW_VIEWS
        }];
        if held {
            batches.push(MAIL_HELD_SHADOW_VIEWS);
        }
        if hide_boards {
            batches.push(BOARDS_HIDDEN_SHADOW_VIEWS);
        }
        let reader = if always_exclude_private {
            raw_sql::Reader::Public
        } else if locked {
            raw_sql::Reader::Locked
        } else {
            raw_sql::Reader::Open
        };
        // Every table the query reads is judged by SQLite's authorizer
        // against its class (raw_sql.rs) while the query is prepared and
        // run; the authorizer is off again before the views are dropped.
        let shadow = raw_sql::ShadowViews::new(&batches);
        let result = conn
            .execute_batch(&shadow.sql)
            .map_err(anyhow::Error::from)
            .and_then(|()| {
                // under the caller's query deadline, if it has one (an Ask
                // lookup): a query past it stops, and the views are dropped
                // below with no deadline on that statement
                deadline::bounded(&mut conn, |conn| {
                    raw_sql::run_guarded(conn, reader, &shadow, |conn, prepared| {
                        Self::run_read_query(conn, trimmed, max_rows, prepared)
                    })
                })
            });
        let dropped = conn.execute_batch(VAULT_SHADOW_DROP);
        let rows = result?;
        dropped?;
        Ok(rows)
    }

    /// `prepared` is called once the statement is prepared, before it runs.
    fn run_read_query(
        conn: &Connection,
        trimmed: &str,
        max_rows: usize,
        prepared: &dyn Fn(),
    ) -> Result<(Vec<String>, Vec<Vec<JsonValue>>)> {
        let mut stmt = conn.prepare(trimmed)?;
        if !stmt.readonly() {
            return Err(anyhow::anyhow!("only read-only queries are allowed"));
        }
        prepared();
        let columns: Vec<String> = stmt.column_names().map(String::from).collect();
        let column_count = columns.len();
        let mut rows_out = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if rows_out.len() >= max_rows {
                break;
            }
            let mut out = Vec::with_capacity(column_count);
            for i in 0..column_count {
                let value = match row.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => JsonValue::Null,
                    rusqlite::types::ValueRef::Integer(v) => serde_json::json!(v),
                    rusqlite::types::ValueRef::Real(v) => serde_json::json!(v),
                    rusqlite::types::ValueRef::Text(t) => {
                        serde_json::json!(String::from_utf8_lossy(t))
                    }
                    rusqlite::types::ValueRef::Blob(b) => {
                        serde_json::json!(format!("<blob {} bytes>", b.len()))
                    }
                };
                out.push(value);
            }
            rows_out.push(out);
        }
        Ok((columns, rows_out))
    }

    /// Timestamp of the newest mutation of a kind (refresh gating etc.).
    pub fn latest_mutation_ts(&self, kind: &str) -> Result<Option<String>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT ts FROM mutations WHERE kind = ?1 ORDER BY seq DESC LIMIT 1",
            [kind],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Append an arbitrary audit event to the mutations log (used for
    /// user-invoked actions like deep queries).
    pub fn record_event(&self, actor: &Actor, kind: &str, payload: &JsonValue) -> Result<()> {
        let conn = self.lock();
        record_mutation(
            &conn,
            actor,
            kind,
            &format!("{kind}:{}", now_utc()),
            payload,
        )?;
        Ok(())
    }

    /// Latest `<kind>_ingest_done` event per kind — the Integrations
    /// cards' "last import" line. Returns (kind, ts, payload).
    pub fn latest_ingest_events(&self) -> Result<Vec<(String, String, JsonValue)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT kind, ts, payload, MAX(seq) FROM mutations
             WHERE kind LIKE '%_ingest_done' GROUP BY kind",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|r| {
            r.map(|(kind, ts, payload)| {
                let payload = serde_json::from_str(&payload).unwrap_or(JsonValue::Null);
                (kind, ts, payload)
            })
            .map_err(Into::into)
        })
        .collect()
    }

    /// Stamp a completed local-source refresh in the mutations log.
    pub fn record_refresh(&self, actor: &Actor, ts: &str, summary: &JsonValue) -> Result<()> {
        let conn = self.lock();
        record_mutation(
            &conn,
            actor,
            "sources_refreshed",
            &format!("sources_refreshed:{ts}"),
            summary,
        )?;
        Ok(())
    }

    /// Latest mutation cursor (0 if empty).
    pub fn latest_cursor(&self) -> Result<i64> {
        let conn = self.lock();
        let seq: i64 =
            conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM mutations", [], |row| {
                row.get(0)
            })?;
        Ok(seq)
    }

    /// Row counts for status displays and the brain index.
    pub fn counts(&self) -> Result<StoreCounts> {
        let conn = self.lock();
        let count = |table: &str| -> rusqlite::Result<i64> {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
        };
        // Locked counts exclude private rows entirely — no "N hidden".
        let guard = self.scope_guard("scope");
        Ok(StoreCounts {
            // Index-only on both sides: the bare count walks the smallest
            // index and the private count is exactly the partial index
            // `idx_episodes_private_id` — `WHERE 1=1 AND scope != 'private'`
            // instead reads every row of a multi-GB table.
            episodes: if guard.is_empty() {
                count("episodes")?
            } else {
                count("episodes")? - count("episodes WHERE scope = 'private'")?
            },
            entities: count(&format!("entities WHERE merged_into IS NULL{guard}"))?,
            edges: count(&format!("edges WHERE t_expired IS NULL{guard}"))?,
            mutations: count("mutations")?,
            quarantine_pending: count("quarantine WHERE status = 'pending'")?,
            review_pending: count("merge_review_queue WHERE resolution IS NULL")?,
            // Proposed self-model rows + fresh opportunities await the
            // same Tend gate; private spheres/evidence stay uncounted
            // while locked (no "N hidden").
            propositions_pending: count(&format!(
                "self_model WHERE status = 'proposed'{}",
                self.scope_guard("sphere")
            ))?,
            opportunities_pending: count(&format!(
                "opportunities o JOIN episodes e ON e.id = o.episode_id
                     JOIN self_model s ON s.id = o.seeking_id
                 WHERE o.status = 'pending' AND e.superseded_by IS NULL{}{}",
                self.scope_guard("e.scope"),
                self.scope_guard("s.sphere")
            ))?,
            // Lint inputs exclude private at the source (cloud-pass
            // rule), so the count needs no guard.
            lint_pending: count("lint_findings WHERE resolution IS NULL")?,
            // v60: "were you in the car?" yes/no questions
            trips_pending: count("trip_attribution WHERE status = 'pending'")?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreCounts {
    pub episodes: i64,
    pub entities: i64,
    pub edges: i64,
    pub mutations: i64,
    pub quarantine_pending: i64,
    pub review_pending: i64,
    pub propositions_pending: i64,
    pub opportunities_pending: i64,
    pub lint_pending: i64,
    #[serde(default)]
    pub trips_pending: i64,
}

/// Append a mutation inside an existing connection/transaction. Returns
/// false if the idempotency key was already present (retried write).
pub(crate) fn record_mutation(
    conn: &Connection,
    actor: &Actor,
    kind: &str,
    idempotency_key: &str,
    payload: &JsonValue,
) -> Result<bool> {
    let changed = conn.execute(
        "INSERT OR IGNORE INTO mutations (ts, actor, session_id, idempotency_key, kind, payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            now_utc(),
            actor.actor,
            actor.session_id,
            idempotency_key,
            kind,
            payload.to_string()
        ],
    )?;
    Ok(changed > 0)
}

/// Read one row as a JSON object of all its columns — the post-image the
/// operational journal stores. None if the row is absent.
pub(crate) fn row_as_json(conn: &Connection, table: &str, id: &str) -> Result<Option<JsonValue>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE id = ?1"))?;
    let cols: Vec<String> = stmt.column_names().map(String::from).collect();
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => {
            let mut obj = serde_json::Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v: rusqlite::types::Value = row.get(i)?;
                obj.insert(
                    c.clone(),
                    match v {
                        rusqlite::types::Value::Null => JsonValue::Null,
                        rusqlite::types::Value::Integer(n) => JsonValue::from(n),
                        rusqlite::types::Value::Real(f) => JsonValue::from(f),
                        rusqlite::types::Value::Text(t) => JsonValue::from(t),
                        rusqlite::types::Value::Blob(b) => {
                            JsonValue::from(String::from_utf8_lossy(&b).into_owned())
                        }
                    },
                );
            }
            Ok(Some(JsonValue::Object(obj)))
        }
        None => Ok(None),
    }
}

/// Convert a JSON value from a journal post-image back to a SQLite value.
pub(crate) fn json_to_sql(v: &JsonValue) -> rusqlite::types::Value {
    use rusqlite::types::Value;
    match v {
        JsonValue::Null => Value::Null,
        JsonValue::Number(n) if n.is_i64() => Value::Integer(n.as_i64().unwrap()),
        JsonValue::Number(n) => Value::Real(n.as_f64().unwrap_or(0.0)),
        JsonValue::Bool(b) => Value::Integer(*b as i64),
        JsonValue::String(t) => Value::Text(t.clone()),
        other => Value::Text(other.to_string()),
    }
}

/// Append an operational-journal entry (append-only, content-bearing). The
/// entry_id folds a hash of the post-image so identical retries dedup while
/// distinct edits in the same instant stay separate. See `journal_row`.
/// The tables whose sync legs page by a relay stamp (v57), with the
/// column their old cursor used (for the backfill).
pub(crate) const RELAY_STAMPED: &[(&str, &str)] = &[
    ("contact_card", "updated_at"),
    ("device_state", "ingest_time"),
    ("location_observation", "ingest_time"),
    ("llm_usage", "ts"),
    (
        "notifications",
        "MAX(ts, COALESCE(read_at, ''), COALESCE(dismissed_at, ''))",
    ),
    ("plugin_kv", "updated_at"),
    ("syslog", "ts"),
    ("health_points", "ts"),
    ("extraction_verdicts", "ts"),
    ("grants", "COALESCE(updated_at, created_at)"),
    ("shared_items", "created_at"),
    ("governance", "updated_at"),
    ("agent_tasks", "updated_at"),
    ("agent_approvals", "updated_at"),
    ("agent_directory", "updated_at"),
];

/// Millisecond UTC — the relay stamp's resolution (seconds lost rows
/// written in the same second as a page was cut).
pub(crate) const RELAY_NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// DDL for one relay-stamped table: the column, its backfill (seconds
/// stamps padded to .000Z so they order correctly against new ones), an
/// index, and the two triggers. `on_update` narrows the update trigger
/// (e.g. "OF scope").
pub(crate) fn relay_stamp_sql(
    table: &str,
    column: &str,
    backfill: &str,
    on_update: &str,
) -> String {
    format!(
        "ALTER TABLE {table} ADD COLUMN {column} TEXT;
         UPDATE {table} SET {column} = CASE
             WHEN length(b) = 20 AND substr(b, 20, 1) = 'Z' THEN substr(b, 1, 19) || '.000Z'
             ELSE b END
           FROM (SELECT rowid AS r, {backfill} AS b FROM {table}) AS src
           WHERE {table}.rowid = src.r AND src.b IS NOT NULL;
         CREATE INDEX idx_{table}_{column} ON {table}({column});
         CREATE TRIGGER {table}_{column}_ins AFTER INSERT ON {table} BEGIN
             UPDATE {table} SET {column} = {RELAY_NOW} WHERE rowid = NEW.rowid;
         END;
         CREATE TRIGGER {table}_{column}_upd AFTER UPDATE {on_update} ON {table}
             WHEN NEW.{column} IS OLD.{column} BEGIN
             UPDATE {table} SET {column} = {RELAY_NOW} WHERE rowid = NEW.rowid;
         END;"
    )
}

/// The cursor after one page of a relay-stamped export: the largest
/// stamp among the first `limit` rows past `since`, with the page's own
/// filter (`from_where` must use ?1 for `since`) and order.
pub(crate) fn page_cursor(
    conn: &Connection,
    column: &str,
    from_where: &str,
    since: &str,
    limit: usize,
) -> Result<String> {
    let max: Option<String> = conn.query_row(
        &format!(
            "SELECT MAX(s) FROM (SELECT {column} AS s {from_where} ORDER BY {column} LIMIT ?2)"
        ),
        rusqlite::params![since, limit as i64],
        |row| row.get(0),
    )?;
    Ok(max.unwrap_or_else(|| since.to_string()))
}

pub(crate) fn journal_op(
    conn: &Connection,
    actor: &Actor,
    entity_kind: &str,
    entity_id: &str,
    op: &str,
    post_image: Option<&JsonValue>,
) -> Result<()> {
    journal_op_at(
        conn,
        actor,
        entity_kind,
        entity_id,
        op,
        post_image,
        &now_utc(),
    )
}

/// Does `sql` reach the tables behind the shadow views through a schema
/// name: a name qualified with the `main` schema, in any spelling SQLite
/// reads as one — any case, quoted (`"main"`, `` `main` ``, `[main]`, or
/// `'main'`, which SQLite takes as a name before a dot), with whitespace or
/// comments before the dot (whitespace as SQLite's tokenizer reads it: a
/// vertical tab within a run, a U+FEFF byte-order mark where a token would
/// begin) — or an ATTACH, which would give the database
/// file a schema name of its own on this connection. Text inside a string
/// literal, a quoted name or a comment is no schema (`'domain.com'` is a
/// string).
fn names_another_schema(sql: &str) -> bool {
    let b = sql.as_bytes();
    let mut i = 0;
    // the token read last (comments and whitespace aside) was a `main`
    let mut after_main = false;
    // no token read yet (comments and whitespace aside)
    let mut first = true;
    while i < b.len() {
        match b[i] {
            // SQLite's whitespace: a run of it goes on through a vertical
            // tab (one where a token would begin is an error to SQLite, so
            // reading it as whitespace there only makes this stricter)
            b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => i += 1,
            // and a byte-order mark is whitespace where a token would begin
            // (inside a name it is part of the name, as below)
            0xef if b.get(i + 1) == Some(&0xbb) && b.get(i + 2) == Some(&0xbf) => i += 3,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i += 2;
            }
            b'.' if after_main => return true,
            quote @ (b'\'' | b'"' | b'`' | b'[') => {
                let close = if quote == b'[' { b']' } else { quote };
                let mut value = Vec::new();
                i += 1;
                while i < b.len() {
                    if b[i] == close {
                        // a doubled quote is one quote character
                        if close != b']' && b.get(i + 1) == Some(&close) {
                            value.push(close);
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    value.push(b[i]);
                    i += 1;
                }
                i += 1;
                after_main = value.eq_ignore_ascii_case(b"main");
                first = false;
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                let start = i;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'_'
                        || b[i] == b'$'
                        || b[i] >= 0x80)
                {
                    i += 1;
                }
                let word = &b[start..i];
                if first && word.eq_ignore_ascii_case(b"attach") {
                    return true;
                }
                after_main = word.eq_ignore_ascii_case(b"main");
                first = false;
            }
            _ => {
                after_main = false;
                first = false;
                i += 1;
            }
        }
    }
    false
}

/// `journal_op` stamped `ts` — for a writer whose entry must not sort
/// before the row's own stamp (a delete tombstone wins only at or after
/// it).
pub(crate) fn journal_op_at(
    conn: &Connection,
    actor: &Actor,
    entity_kind: &str,
    entity_id: &str,
    op: &str,
    post_image: Option<&JsonValue>,
    ts: &str,
) -> Result<()> {
    use std::hash::{Hash, Hasher};
    let body = post_image.map(|p| p.to_string()).unwrap_or_default();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut hasher);
    let entry_id = format!("{entity_kind}:{entity_id}:{ts}:{op}:{:x}", hasher.finish());
    conn.execute(
        "INSERT OR IGNORE INTO op_journal
             (entry_id, entity_kind, entity_id, op, post_image, actor, ts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            entry_id,
            entity_kind,
            entity_id,
            op,
            post_image.map(|p| p.to_string()),
            actor.actor,
            ts
        ],
    )?;
    Ok(())
}

/// Journal the CURRENT state of `table`/`id` (read now, stored as the
/// post-image). Call BEFORE a hard delete so the tombstone still carries the
/// last content. `op` is create | update | delete.
pub(crate) fn journal_row(
    conn: &Connection,
    actor: &Actor,
    entity_kind: &str,
    table: &str,
    id: &str,
    op: &str,
) -> Result<()> {
    let post = row_as_json(conn, table, id)?;
    journal_op(conn, actor, entity_kind, id, op, post.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_schema_name_is_found_in_every_spelling() {
        for sql in [
            "SELECT * FROM main.episodes",
            "select * from MAIN.episodes",
            "SELECT * FROM \"main\".episodes",
            "SELECT * FROM \"MaIn\" . episodes",
            "SELECT * FROM `main`.episodes",
            "SELECT * FROM [main].episodes",
            "SELECT * FROM 'main'.episodes",
            "SELECT * FROM main/**/.episodes",
            "SELECT * FROM main /* .x */ -- y\n\t. episodes",
            "SELECT * FROM x JOIN main.episodes e ON 1",
            "SELECT main.episodes.body FROM episodes",
            "ATTACH '/tmp/h.db' AS y",
            " /* a */ attach database 'h.db' AS y",
            // SQLite's whitespace: a vertical tab continues a run of it, a
            // byte-order mark is a token of it wherever a token can start
            "SELECT * FROM main \u{0b} .episodes",
            "SELECT * FROM main\r\u{0b}\u{0b}.episodes",
            "SELECT * FROM main \u{feff}.episodes",
            "SELECT * FROM main/**/\u{feff}\u{feff}.episodes",
            "SELECT * FROM `main`\u{feff}.episodes",
            "SELECT * FROM x,\u{feff}main.episodes",
            "\u{feff}ATTACH 'h.db' AS y",
            "/* a */\u{feff}attach 'h.db' AS y",
            " \u{0b}ATTACH 'h.db' AS y",
        ] {
            assert!(names_another_schema(sql), "{sql}");
        }
        for sql in [
            "SELECT * FROM episodes",
            "SELECT * FROM episodes WHERE body LIKE '%domain.com%'",
            "SELECT * FROM episodes WHERE body = 'main.c'",
            "SELECT * FROM episodes WHERE source = 'main'",
            "SELECT \"main.x\" FROM episodes",
            "SELECT * FROM domain.episodes",
            "SELECT * FROM mainly.episodes",
            "SELECT * FROM temp.episodes",
            "SELECT * FROM episodes -- main.episodes",
            "SELECT * FROM episodes /* main.episodes */",
            "SELECT 'it''s main'.length FROM episodes",
            "SELECT main FROM episodes",
            "SELECT 3.5, main + 1 FROM episodes",
            "SELECT 'attach' FROM episodes",
            "SELECT attach FROM episodes",
        ] {
            assert!(!names_another_schema(sql), "{sql}");
        }
    }

    #[test]
    fn test_every_shadow_view_is_dropped() {
        // a view created for a locked read and never dropped makes the next
        // locked read fail ("view … already exists") — 0.5.92's mail_threads
        for name in [
            VAULT_SHADOW_VIEWS,
            MAIL_HELD_SHADOW_VIEWS,
            LIVE_SHADOW_VIEWS,
            BOARDS_HIDDEN_SHADOW_VIEWS,
        ]
        .iter()
        .flat_map(|views| views.split("CREATE TEMP VIEW ").skip(1))
        .filter_map(|v| v.split_whitespace().next())
        {
            assert!(
                VAULT_SHADOW_DROP.contains(&format!("DROP VIEW IF EXISTS temp.{name};")),
                "{name} is created in VAULT_SHADOW_VIEWS but never dropped"
            );
        }
    }

    #[test]
    fn test_raw_sql_reads_drafts_and_matches_only_of_threads_it_may_see() {
        use crate::store::mail::MailSeen;
        use crate::store::mail_watch::MailMatch;
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("t.db")).unwrap();
        let a = Actor::new("human:owner");
        let seen = |id: &str| MailSeen {
            account: "me@x.example".into(),
            message_id: id.into(),
            from: "Sender <sender@x.example>".into(),
            from_addr: "sender@x.example".into(),
            subject: "A question".into(),
            primary: true,
            ..Default::default()
        };
        let open = s.mail_observe(&a, &seen("open@x")).unwrap().unwrap();
        let closed = s.mail_observe(&a, &seen("closed@x")).unwrap().unwrap();
        // asked for while both threads were ordinary
        let d_open = s
            .mail_draft_request(&a, Some(&open), None, Some("yes"), false, None)
            .unwrap();
        let d_closed = s
            .mail_draft_request(&a, Some(&closed), None, Some("no"), false, None)
            .unwrap();
        // an ember's draft names the message it answers, not its thread
        let d_by_message = s
            .mail_draft_request(&a, None, Some("closed@x"), None, false, Some("ok"))
            .unwrap();
        let d_by_open_message = s
            .mail_draft_request(&a, None, Some("open@x"), None, false, Some("ok"))
            .unwrap();
        let queue = |id: &str, thread: Option<&str>| MailMatch {
            plugin: "watcher".into(),
            watch: "w1".into(),
            watch_name: "all".into(),
            thread_id: thread.map(String::from),
            message_id: id.into(),
            ..Default::default()
        };
        s.mail_match_add(&queue("open@x", Some(&open))).unwrap();
        s.mail_match_add(&queue("closed@x", Some(&closed))).unwrap();
        // no thread named, none joined here, or one that isn't here
        s.mail_match_add(&queue("loose@x", None)).unwrap();
        s.mail_match_add(&queue("elsewhere@x", Some("mt_not_here")))
            .unwrap();
        assert!(s.mail_thread_make_private(&a, &closed).unwrap());

        let ids = |sql: &str| -> std::collections::BTreeSet<String> {
            let (_, rows) = s.read_query(sql, 100).unwrap();
            rows.iter()
                .map(|r| r[0].as_str().unwrap().to_string())
                .collect()
        };
        let set = |v: &[&str]| -> std::collections::BTreeSet<String> {
            v.iter().map(|x| x.to_string()).collect()
        };
        // locked: only the ordinary thread's rows
        let ordinary = set(&[&d_open.id, &d_by_open_message.id]);
        assert_eq!(ids("SELECT id FROM mail_drafts"), ordinary);
        assert_eq!(ids("SELECT message_id FROM mail_matches"), set(&["open@x"]));
        // the tables behind the views can't be named, in any spelling
        for sql in [
            "SELECT id FROM main.mail_drafts",
            "SELECT id FROM \"main\".mail_drafts",
            "SELECT id FROM `MAIN`.mail_drafts",
            "SELECT id FROM [main].mail_drafts",
            "SELECT id FROM 'main'.mail_drafts",
            "SELECT id FROM main /* a */ . mail_drafts",
            "SELECT id FROM main -- a\n.mail_drafts",
            "SELECT message_id FROM \"Main\"\n.\"mail_matches\"",
            "SELECT id FROM mail_drafts WHERE id IN (SELECT id FROM \"main\".mail_drafts)",
            // a vertical tab inside a run of whitespace, and a byte-order
            // mark where a token could start, are whitespace to SQLite
            "SELECT id FROM main \u{0b} .mail_drafts",
            "SELECT message_id FROM main\t\u{0b}.mail_matches",
            "SELECT id FROM main \u{feff}.mail_drafts",
            "SELECT message_id FROM \"main\"\u{feff}.mail_matches",
            "SELECT d.id FROM mail_threads t,\u{feff}main.mail_drafts d",
        ] {
            assert!(s.read_query(sql, 100).is_err(), "{sql}");
            assert!(s.read_query_public(sql, 100).is_err(), "{sql}");
        }
        // nor reached under a schema name of the reader's own
        let file = tmp.path().join("t.db");
        for attach in [
            format!("ATTACH '{}' AS y", file.display()),
            format!("\u{feff}ATTACH '{}' AS y", file.display()),
            format!("/* a */\u{feff}attach '{}' AS y", file.display()),
            format!(" \u{0b}ATTACH '{}' AS y", file.display()),
        ] {
            assert!(s.read_query(&attach, 1).is_err(), "{attach}");
            assert!(s.read_query("SELECT id FROM y.mail_drafts", 100).is_err());
        }
        // text that only reads like one is no schema
        assert_eq!(
            ids("SELECT id FROM mail_drafts WHERE 'domain.com' != \"id\" -- main.x"),
            ordinary
        );
        // while mail is held, none at all
        s.set_mail_held(true);
        assert!(ids("SELECT id FROM mail_drafts").is_empty());
        assert!(ids("SELECT message_id FROM mail_matches").is_empty());
        assert!(ids("SELECT id FROM mail_threads").is_empty());
        s.set_mail_held(false);
        // open: every row
        {
            let _v = enter_viewer("session:owner");
            s.vault_unlock(15);
            assert_eq!(
                ids("SELECT id FROM mail_drafts"),
                set(&[
                    &d_open.id,
                    &d_closed.id,
                    &d_by_message.id,
                    &d_by_open_message.id
                ])
            );
            assert_eq!(
                ids("SELECT message_id FROM mail_matches"),
                set(&["open@x", "closed@x", "loose@x", "elsewhere@x"])
            );
        }
        // locked again: the views were dropped and are made afresh
        assert_eq!(ids("SELECT id FROM mail_drafts"), ordinary);
    }
    use serde_json::json;

    #[test]
    fn test_vault_unlock_belongs_to_its_viewer() {
        let store = Store::open_in_memory().unwrap();
        {
            let _a = enter_viewer("session:a");
            store.vault_unlock(15);
            assert!(
                !store.vault_status().0,
                "the viewer who unlocked sees private"
            );
            assert_eq!(store.scope_guard("e.scope"), "");
        }
        {
            let _b = enter_viewer("key:b");
            assert!(store.vault_status().0, "another viewer stays locked");
            assert_eq!(store.scope_guard("e.scope"), " AND e.scope != 'private'");
        }
        assert!(store.vault_status().0, "a read with no viewer stays locked");

        // A captured scope carries the viewer (and its areas) to another thread.
        let scope = {
            let _a = enter_viewer("session:a");
            capture_read_scope()
        };
        std::thread::scope(|s| {
            s.spawn(|| {
                let _g = scope.enter();
                assert!(!store.vault_status().0);
            });
            s.spawn(|| assert!(store.vault_status().0, "an uncarried thread reads locked"));
        });
        let areas = ReadScope::new("key:c", Some(&["work".to_string(), "bogus".to_string()]));
        {
            let _g = areas.enter();
            assert_eq!(
                store.scope_guard("e.scope"),
                " AND e.scope != 'private' AND e.scope IN ('work')"
            );
        }
        assert_eq!(
            store.scope_guard("e.scope"),
            " AND e.scope != 'private'",
            "the guard restores"
        );

        // Locking, or the session ending, closes only that viewer's view.
        store.vault_forget("session:a");
        let _a = enter_viewer("session:a");
        assert!(store.vault_status().0);
    }

    #[test]
    fn test_open_and_migrate() {
        let store = Store::open_in_memory().unwrap();
        let counts = store.counts().unwrap();
        assert_eq!(counts.episodes, 0);
        assert_eq!(counts.entities, 0);
    }

    #[test]
    fn test_migration_idempotent_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        drop(Store::open(&path).unwrap());
        // Re-open: user_version is set, schema not re-created.
        let store = Store::open(&path).unwrap();
        assert_eq!(store.counts().unwrap().episodes, 0);
    }

    /// A v73 database an earlier build of v73 made, without
    /// `agent_tasks.harness` or the agent-run indexes, or with the long-run
    /// index on when runs finished alone, gets them when it is opened: a
    /// task's run then starts and ends there. (It has none of v74's, v75's,
    /// v76's or v78's columns and tables either, which the same open adds.)
    #[test]
    fn test_an_earlier_v73_database_gets_the_agent_task_additions() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        {
            let store = Store::open(&path).unwrap();
            let conn = store.lock();
            conn.execute_batch(
                "DROP INDEX idx_agent_tasks_order;
                 ALTER TABLE agent_tasks DROP COLUMN order_id;
                 ALTER TABLE agent_tasks DROP COLUMN order_slot;
                 ALTER TABLE agent_tasks DROP COLUMN clearance_at;
                 ALTER TABLE agent_tasks DROP COLUMN order_gen;
                 DROP TABLE orders;
                 DROP TABLE order_consumed;
                 DROP INDEX idx_agent_tasks_finished;
                 DROP INDEX idx_agent_tasks_span;
                 CREATE INDEX idx_agent_tasks_long ON agent_tasks(finished_at)
                     WHERE started_at IS NOT NULL
                       AND IFNULL(julianday(finished_at) - julianday(started_at), 2) > 1;
                 ALTER TABLE agent_tasks DROP COLUMN harness;
                 DROP INDEX idx_agents_key_id;
                 ALTER TABLE governance DROP COLUMN clearance;
                 ALTER TABLE governance DROP COLUMN clearance_at;
                 ALTER TABLE agent_tasks DROP COLUMN taint_labels;
                 ALTER TABLE agent_tasks DROP COLUMN brief_limited;
                 ALTER TABLE agent_tasks DROP COLUMN brief_labels;
                 ALTER TABLE ask_log DROP COLUMN taint_labels;
                 ALTER TABLE ask_log DROP COLUMN asked_by;
                 ALTER TABLE governance DROP COLUMN charter;
                 ALTER TABLE governance DROP COLUMN charter_at;
                 ALTER TABLE agent_tasks DROP COLUMN preset;
                 ALTER TABLE agent_tasks DROP COLUMN chain_from;
                 ALTER TABLE agent_tasks DROP COLUMN output_labels;",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 73).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let owner = Actor::new("human:owner");
        let task = store
            .create_agent_task(&owner, None, None, "r", "b", &[], None, false)
            .unwrap();
        store
            .start_agent_task_run(&owner, &task.id, "claude_code", None, None)
            .unwrap();
        store
            .set_agent_task_status(&owner, &task.id, "done", Some("ok"), None, None)
            .unwrap();
        let (harness, finished): (Option<String>, Option<String>) = store
            .lock()
            .query_row(
                "SELECT harness, finished_at FROM agent_tasks WHERE id = ?1",
                [&task.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(harness.as_deref(), Some("claude_code"));
        assert!(finished.is_some());
        let indexes: Vec<String> = {
            let conn = store.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'index'
                     AND name IN ('idx_agent_tasks_finished', 'idx_agent_tasks_long',
                                  'idx_agent_tasks_span')
                     ORDER BY name",
                )
                .unwrap();
            let names = stmt
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            names
        };
        assert_eq!(
            indexes,
            ["idx_agent_tasks_finished", "idx_agent_tasks_span"]
        );
        let v74_columns: i64 = store
            .lock()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM pragma_table_info('governance')
                             WHERE name IN ('clearance', 'clearance_at'))
                      + (SELECT COUNT(*) FROM pragma_table_info('agent_tasks')
                             WHERE name IN ('taint_labels', 'brief_limited', 'brief_labels'))
                      + (SELECT COUNT(*) FROM pragma_table_info('ask_log')
                             WHERE name IN ('taint_labels', 'asked_by'))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(v74_columns, 7, "v74's columns are added to a v73 file");
        let key_index: bool = store
            .lock()
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master
                 WHERE type = 'index' AND name = 'idx_agents_key_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(key_index, "v74's index is made on a v73 file");
        let v75_columns: i64 = store
            .lock()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM pragma_table_info('governance')
                             WHERE name = 'charter')
                      + (SELECT COUNT(*) FROM pragma_table_info('agent_tasks')
                             WHERE name IN ('preset', 'chain_from', 'output_labels'))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(v75_columns, 4, "v75's columns are added to a v73 file");
        let v76_column: bool = store
            .lock()
            .query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('governance')
                 WHERE name = 'charter_at'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(v76_column, "v76's column is added to a v73 file");
        let v78_made: i64 = store
            .lock()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM pragma_table_info('agent_tasks')
                             WHERE name IN ('order_id', 'order_slot', 'clearance_at',
                                            'order_gen'))
                      + (SELECT COUNT(*) FROM sqlite_master
                             WHERE (type = 'table' AND name IN ('orders', 'order_consumed'))
                                OR (type = 'index' AND name = 'idx_agent_tasks_order'))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            v78_made, 7,
            "v78's columns and tables are made on a v73 file"
        );
        let version: i64 = store
            .lock()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn test_read_query_guard() {
        let store = Store::open_in_memory().unwrap();
        // Reads work and are capped.
        let (columns, rows) = store
            .read_query("SELECT 1 AS one UNION SELECT 2 UNION SELECT 3", 2)
            .unwrap();
        assert_eq!(columns, vec!["one"]);
        assert_eq!(rows.len(), 2);
        // Writes are rejected before execution.
        assert!(store
            .read_query("UPDATE episodes SET scope='x'", 10)
            .is_err());
        assert!(store
            .read_query("SELECT 1; DROP TABLE episodes", 10)
            .is_err());
        assert_eq!(store.counts().unwrap().episodes, 0);
    }

    #[test]
    fn test_mutation_log_and_feed() {
        let store = Store::open_in_memory().unwrap();
        let actor = Actor::new("human:test");
        {
            let conn = store.lock();
            assert!(record_mutation(&conn, &actor, "test", "key1", &json!({"a": 1})).unwrap());
            // Idempotent retry is a no-op.
            assert!(!record_mutation(&conn, &actor, "test", "key1", &json!({"a": 1})).unwrap());
            assert!(record_mutation(&conn, &actor, "test", "key2", &json!({"b": 2})).unwrap());
        }
        let feed = store.mutations_since(0, 10).unwrap();
        assert_eq!(feed.len(), 2);
        assert_eq!(feed[0].kind, "test");
        assert_eq!(feed[0].payload, json!({"a": 1}));

        let feed = store.mutations_since(feed[0].seq, 10).unwrap();
        assert_eq!(feed.len(), 1);
        // Seq numbers may have gaps (ignored idempotent retries still burn
        // AUTOINCREMENT ids); the cursor contract is only monotonicity.
        assert_eq!(store.latest_cursor().unwrap(), feed[0].seq);
    }

    /// Multi-node M4: a row written on A, relayed through a hub, must
    /// reach C even though C's cursor on the hub is already past the
    /// row's own (older) timestamp — the case sender-stamp cursors lost.
    #[test]
    fn test_relay_through_a_hub_reaches_a_third_node() {
        use crate::provider::Usage;
        let (a, hub, c) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let me = Actor::new("human:test");
        // A writes first (older stamps)…
        a.record_llm_usage(
            "local",
            "ask",
            None,
            "anthropic",
            "claude-opus-4-8",
            "high",
            &Usage {
                input_tokens: 7,
                ..Default::default()
            },
            1,
            "ok",
        )
        .unwrap();
        a.notify(&me, "test:a", "info", "from A", "", None, Some("a1"))
            .unwrap();
        let task = a
            .create_agent_task(
                &me,
                None,
                None,
                "from A",
                "brief",
                &["read".into()],
                None,
                false,
            )
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // …then the hub has something newer of its own, and C syncs it,
        // so C's cursors sit past A's stamps.
        hub.notify(&me, "test:hub", "info", "from hub", "", None, Some("h1"))
            .unwrap();
        hub.record_llm_usage(
            "cloud",
            "ask",
            None,
            "anthropic",
            "claude-opus-4-8",
            "high",
            &Usage::default(),
            1,
            "ok",
        )
        .unwrap();
        let c_notif = {
            let p = hub.notifications_since("", 500).unwrap();
            c.apply_notifications(&p).unwrap();
            p["next"].as_str().unwrap().to_string()
        };
        let c_usage = {
            let p = hub.llm_usage_since("", 500).unwrap();
            c.apply_llm_usage(&p).unwrap();
            p["next"].as_str().unwrap().to_string()
        };
        let c_agents = {
            let p = hub.agents_sync_export("").unwrap();
            c.agents_sync_apply(&p).unwrap();
            p["next"].as_str().unwrap().to_string()
        };
        std::thread::sleep(std::time::Duration::from_millis(20));
        // The hub now receives A's older rows.
        hub.apply_notifications(&a.notifications_since("", 500).unwrap())
            .unwrap();
        hub.apply_llm_usage(&a.llm_usage_since("", 500).unwrap())
            .unwrap();
        hub.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        // C pulls from the hub with its existing cursors and gets them.
        c.apply_notifications(&hub.notifications_since(&c_notif, 500).unwrap())
            .unwrap();
        c.apply_llm_usage(&hub.llm_usage_since(&c_usage, 500).unwrap())
            .unwrap();
        c.agents_sync_apply(&hub.agents_sync_export(&c_agents).unwrap())
            .unwrap();
        let titles: Vec<String> = c
            .notifications(true, 50)
            .unwrap()
            .into_iter()
            .map(|n| n.title)
            .collect();
        assert!(titles.contains(&"from A".to_string()), "{titles:?}");
        assert_eq!(
            c.llm_usage_since("", 500).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            c.agent_task(&task.id).unwrap().is_some(),
            "an agent task relays too"
        );
        // and a page from an idle exporter doesn't move the cursor backwards
        let idle = hub.notifications_since("9999", 500).unwrap();
        assert_eq!(idle["next"], "9999");
    }

    /// Multi-node M5: a hub relays journal entries from one spoke to
    /// another, and never echoes a spoke's own entries back to it.
    #[test]
    fn test_hub_relays_journal_entries_between_spokes() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let a = Store::open(&home.db_path()).unwrap();
        let hub = Store::open_in_memory().unwrap();
        let id = a
            .add_task(
                &Actor::new("human:a"),
                "plain",
                "from the laptop",
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap();
        let pushed = a.journal_export(0, 500).unwrap();
        hub.apply_journal(&Actor::new("peer:laptop"), &pushed)
            .unwrap();
        // the Mac mini (key "mini") gets the laptop's entry through the hub…
        let for_mini = hub.journal_export_for(0, 500, Some("mini")).unwrap();
        assert!(for_mini["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["entity_id"] == serde_json::json!(id)));
        // …and the laptop doesn't get its own entry echoed back
        let for_laptop = hub.journal_export_for(0, 500, Some("laptop")).unwrap();
        assert!(for_laptop["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["entity_id"] != serde_json::json!(id)));
        // a spoke pushing to its hub still sends only its own entries
        assert!(hub.journal_export(0, 500).unwrap()["entries"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}
