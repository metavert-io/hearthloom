//! WHAT AN AGENT OR A CONNECTED APP CAN SEE, kind by kind (v87).
//!
//! `SEEN_KINDS` is THE ONE TABLE: every kind of data one can be given, its
//! levels, and the words for it. It drives the enforcement (the daemon's
//! `agents/looks.rs` serves a kind only at the level held here) AND all the
//! wording — the connection's card and form, the agent page, the sign-in
//! page, the MCP instructions, the CLI — so what a label says and what a
//! request gets can't drift apart.
//!
//! Memories and health are decided by the CLEARANCE (`clearance.rs`: the
//! memory level and its compartments). Every other kind has a switch of its
//! own, kept beside the clearance in `governance.sees` (JSON, kind →
//! level) and synced on the agents leg last-writer-wins by ITS OWN stamp
//! (`governance.sees_at`, `sees_lww` — the stop switch's rules).
//!
//! IT FAILS CLOSED, and never widens by itself: a kind with no entry was
//! NEVER DECIDED — an agent made before the kind existed, an older node's
//! row — and is off until the owner says yes (the card asks once). A level
//! this build doesn't know, and a row it can't read, are off too. `off`
//! said by the owner goes further than never decided: the saved copies of
//! that kind (`SeenKind::saved_as`, memories of finished to-dos, settled
//! notes, agents' reports) leave the agent's reads as well
//! (`ReadScope::without_saved`), except its own reports.
//!
//! Compartments and content labels keep applying INSIDE each kind. The
//! vault is in no kind, and raw SQL is served by none.
//!
//! EVERY TABLE of the database is decided too (`TABLE_KINDS`): the kind it
//! belongs to, another door it has, or never. A table nobody decided fails
//! `test_every_table_has_a_decision`.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::Serialize;
use serde_json::{json, Value};

use super::charters::{takes_stamp, valid_stamp};
use super::clearance::{agent_id_shaped, governance_row_for};
use super::{record_mutation, Actor, Clearance, MemoryLevel, SavedHidden, Store, LIFE_AREAS};

/// One level of a kind. The first of a kind's levels is always `off`; each
/// next one holds everything the one before it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SeenLevel {
    pub id: &'static str,
    /// What a control calls it.
    pub label: &'static str,
}

/// One kind of data.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct SeenKind {
    pub id: &'static str,
    /// As it is named in a list ("everything but the vault, except notes").
    pub name: &'static str,
    /// What seeing it means, in one plain line.
    pub what: &'static str,
    /// Decided by the clearance (memories, health), not by a switch here.
    pub by_clearance: bool,
    pub levels: &'static [SeenLevel],
    /// The sources of the memories that are saved copies of it: hidden
    /// with it when the owner turns it off.
    #[serde(skip)]
    pub saved_as: &'static [&'static str],
}

const OFF: SeenLevel = SeenLevel {
    id: "off",
    label: "Off",
};
const ON_OFF: &[SeenLevel] = &[
    OFF,
    SeenLevel {
        id: "on",
        label: "On",
    },
];

/// THE TABLE. The order is the order everywhere.
pub const SEEN_KINDS: &[SeenKind] = &[
    SeenKind {
        id: "memories",
        name: "memories",
        what: "What your record has saved",
        by_clearance: true,
        levels: ON_OFF,
        saved_as: &[],
    },
    SeenKind {
        id: "health",
        name: "your health",
        what: "Memories of your health",
        by_clearance: true,
        levels: ON_OFF,
        saved_as: &[],
    },
    SeenKind {
        id: "notes",
        name: "notes",
        what: "Your notes as they are now",
        by_clearance: false,
        levels: ON_OFF,
        saved_as: &["notes"],
    },
    SeenKind {
        id: "tasks",
        name: "tasks and goals",
        what: "Your to-dos and goals, open and done",
        by_clearance: false,
        levels: ON_OFF,
        saved_as: &["desk"],
    },
    SeenKind {
        id: "agents",
        name: "agents and their jobs",
        what: "Which agents you have, what each was asked and where it stands",
        by_clearance: false,
        levels: &[
            OFF,
            SeenLevel {
                id: "status",
                label: "Status only",
            },
            SeenLevel {
                id: "reports",
                label: "Status and reports",
            },
        ],
        saved_as: &["agent"],
    },
    SeenKind {
        id: "origin",
        name: "sources read in place",
        what: "Mail archives, files and accounts Hearthloom reads where they are kept",
        by_clearance: false,
        levels: ON_OFF,
        saved_as: &[],
    },
    SeenKind {
        id: "usage",
        name: "AI usage and cost",
        what: "What AI work used and cost each month",
        by_clearance: false,
        levels: ON_OFF,
        saved_as: &[],
    },
];

/// The kind with this id.
pub fn seen_kind(id: &str) -> Option<&'static SeenKind> {
    SEEN_KINDS.iter().find(|k| k.id == id)
}

/// The kinds with a switch of their own.
pub fn switched_kinds() -> impl Iterator<Item = &'static SeenKind> {
    SEEN_KINDS.iter().filter(|k| !k.by_clearance)
}

impl SeenKind {
    /// The place of a level: 0 = off. A level this build doesn't know is
    /// off.
    fn rank(&self, level: &str) -> usize {
        self.levels.iter().position(|l| l.id == level).unwrap_or(0)
    }

    /// The most of it there is to see.
    pub fn most(&self) -> &'static str {
        self.levels[self.levels.len() - 1].id
    }
}

/// How a table of the database reaches an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// With this kind.
    Kind(&'static str),
    /// Through a door of its own, with rules of its own.
    Door(&'static str),
    /// Never: why.
    Never(&'static str),
}

use TableKind::{Door, Kind, Never};

/// EVERY TABLE, decided. A new table fails the build's tests until it is.
pub const TABLE_KINDS: &[(TableKind, &[&str])] = &[
    (
        Kind("memories"),
        &[
            "chunks",
            "edge_provenance",
            "edges",
            "entities",
            "entity_attributes",
            "episode_entities",
            "episode_fts",
            "episode_origin",
            "episodes",
            "relationships",
            "semantic_pairs",
            "vec_chunks",
        ],
    ),
    (
        Kind("notes"),
        &[
            "note_links",
            "note_mentions",
            "note_neighbors",
            "notes_fts",
            "notes_index",
        ],
    ),
    (
        Kind("tasks"),
        &[
            "goal_projects",
            "intents",
            "standing_queries",
            "task_mentions",
            "tasks",
        ],
    ),
    (
        Kind("agents"),
        &[
            "agent_approvals",
            "agent_directory",
            "agent_log",
            "agent_tasks",
            "agents",
            "nodes",
        ],
    ),
    (Kind("origin"), &["sources"]),
    (Kind("usage"), &["llm_usage"]),
    (
        Door("the board and message tools, by its boards and talk list"),
        &["agent_messages", "board_entries"],
    ),
    (
        Door("the to-do tool, to the agent that made one and the one it is for"),
        &["agent_todos"],
    ),
    (Door("its own conversations, by asker"), &["ask_log"]),
    (Door("a proposal of its own, by its id"), &["quarantine"]),
    (
        Never("secrets, keys and sign-ins"),
        &[
            "api_keys",
            "key_requests",
            "oauth_clients",
            "oauth_tokens",
            "sessions",
            "users",
        ],
    ),
    (
        Never("raw streams of the owner's devices; what they add up to is saved as memories"),
        &[
            "contact_card",
            "device_state",
            "health_sample",
            "location_observation",
            "location_points",
            "metric_points",
            "movement_observation",
            "photo_day",
            "photo_point",
            "photo_replaced",
            "trip_attribution",
            "trip_day",
            "vehicle_profile",
            "visit_day",
        ],
    ),
    (
        Never("the owner's mail as it is triaged; settled mail is saved as memories"),
        &[
            "mail_drafts",
            "mail_ember_views",
            "mail_matches",
            "mail_rules",
            "mail_thread_messages",
            "mail_threads",
            "mail_watches",
        ],
    ),
    (
        Never("what the owner shares with friends"),
        &[
            "friend_groups",
            "grants",
            "peer_groups",
            "shared_items",
            "social_connections",
        ],
    ),
    (
        Never("the owner's rules and settings"),
        &[
            "agent_guidance",
            "channels",
            "consolidation_state",
            "governance",
            "orders",
            "order_consumed",
            "owned_sources",
            "privacy_rules",
            "task_templates",
        ],
    ),
    (
        Never("Hearthloom's own suggestions, waiting for the owner"),
        &[
            "intent_matches",
            "lint_findings",
            "merge_review_queue",
            "notifications",
            "opportunities",
            "self_model",
        ],
    ),
    (
        Never("history and upkeep"),
        &[
            "channel_asks",
            "channel_outbox",
            "entity_renames",
            "extraction_verdicts",
            "health_points",
            "ingest_log",
            "merges",
            "mutations",
            "op_journal",
            "repair_copies",
            "repair_revived",
            "repairs",
            "retirement_rows",
            "retirements",
            "summary_inputs",
            "syslog",
        ],
    ),
    (
        Never("embers and what they keep"),
        &["ember_contributions", "plugin_kv", "plugins"],
    ),
];

/// What one agent or connection may see beside its memory: kind → level,
/// for the kinds with a switch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sees {
    /// As stored. A kind a newer build added is kept, never served.
    levels: BTreeMap<String, String>,
    /// It couldn't be read: everything is off, saved copies too.
    unreadable: bool,
}

impl Sees {
    /// Everything there is to see (the "everything but the vault" preset).
    pub fn everything() -> Self {
        Self::each(|k| k.most())
    }

    /// Every kind off, said by the owner.
    pub fn nothing() -> Self {
        Self::each(|_| "off")
    }

    fn each(level: impl Fn(&SeenKind) -> &'static str) -> Self {
        Sees {
            levels: switched_kinds()
                .map(|k| (k.id.to_string(), level(k).to_string()))
                .collect(),
            unreadable: false,
        }
    }

    /// A stored one. FAILS CLOSED: what doesn't read is off.
    pub fn from_stored(raw: &str) -> Self {
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
            return Sees {
                levels: BTreeMap::new(),
                unreadable: true,
            };
        };
        Sees {
            levels: map
                .into_iter()
                .map(|(k, v)| (k, v.as_str().unwrap_or("off").to_string()))
                .collect(),
            unreadable: false,
        }
    }

    /// The owner's input, checked: every kind and level must be known here.
    pub fn check(raw: &Value) -> Result<Self> {
        let Some(map) = raw.as_object() else {
            return Err(anyhow!("say what it can see as kind: level"));
        };
        let mut levels = BTreeMap::new();
        for (id, level) in map {
            let kind = switched_kinds().find(|k| k.id == id).ok_or_else(|| {
                anyhow!(
                    "{id:?} has no switch — use {}",
                    switched_kinds()
                        .map(|k| k.id)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
            let level = match level {
                Value::Bool(true) => kind.most(),
                Value::Bool(false) => "off",
                Value::String(s) if s == "on" => kind.most(),
                Value::String(s) if kind.levels.iter().any(|l| l.id == s) => s.as_str(),
                _ => {
                    return Err(anyhow!(
                        "{id} is one of {}",
                        kind.levels
                            .iter()
                            .map(|l| l.id)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }
            };
            levels.insert(id.clone(), level.to_string());
        }
        Ok(Sees {
            levels,
            unreadable: false,
        })
    }

    /// These, with `changes` over them (kinds it doesn't name stay).
    pub fn with(mut self, changes: &Sees) -> Self {
        self.unreadable = false;
        for (kind, level) in &changes.levels {
            self.levels.insert(kind.clone(), level.clone());
        }
        self
    }

    /// WHAT BOTH SHOW: each kind at the lower of its two levels. One that
    /// either said no to hides its saved copies (`saved_hidden`); one that
    /// only one of them decided, with a yes, is off and stays undecided.
    pub fn and(&self, other: &Sees) -> Self {
        let mut levels = BTreeMap::new();
        for k in switched_kinds() {
            let (mine, theirs) = (self.level(k.id), other.level(k.id));
            let lower = match k.rank(mine) <= k.rank(theirs) {
                true => mine,
                false => theirs,
            };
            let (i, they) = (self.decided(k.id), other.decided(k.id));
            if (i && they) || (i && mine != k.most()) || (they && theirs != k.most()) {
                levels.insert(k.id.to_string(), lower.to_string());
            }
        }
        Sees {
            levels,
            unreadable: false,
        }
    }

    /// These, with this one kind as `other` has it.
    pub fn with_kind_of(mut self, kind: &str, other: &Sees) -> Self {
        match other.decided(kind) {
            true => (self.levels).insert(kind.to_string(), other.level(kind).to_string()),
            false => self.levels.remove(kind),
        };
        self
    }

    /// The level of a switched kind: `off` for one never decided, one this
    /// build doesn't know, and a level it doesn't know.
    pub fn level(&self, kind: &str) -> &'static str {
        let Some(known) = switched_kinds().find(|k| k.id == kind) else {
            return "off";
        };
        let held = self.levels.get(kind).map(String::as_str).unwrap_or("off");
        known.levels[known.rank(held)].id
    }

    /// Is this kind on, at any level?
    pub fn on(&self, kind: &str) -> bool {
        self.level(kind) != "off"
    }

    /// Is this kind on at `level` or more?
    pub fn reaches(&self, kind: &str, level: &str) -> bool {
        switched_kinds()
            .find(|k| k.id == kind)
            .is_some_and(|k| k.rank(level) > 0 && k.rank(self.level(kind)) >= k.rank(level))
    }

    /// Is any kind on?
    pub fn any(&self) -> bool {
        switched_kinds().any(|k| self.on(k.id))
    }

    /// Did the owner ever say yes or no to this kind? (A row that can't be
    /// read asks nothing: it is off.)
    pub fn decided(&self, kind: &str) -> bool {
        self.unreadable || self.levels.contains_key(kind)
    }

    /// The kinds the owner never decided: off, and the card asks.
    pub fn undecided(&self) -> Vec<&'static SeenKind> {
        switched_kinds().filter(|k| !self.decided(k.id)).collect()
    }

    /// The sources of saved copies the owner's NO hides: of every kind
    /// decided off (never of one only not decided yet — an existing agent
    /// neither gains nor loses by a kind being added). `agent` also while
    /// its reports are off (`status`).
    fn saved_hidden(&self) -> Vec<&'static str> {
        switched_kinds()
            .filter(|k| self.decided(k.id) && self.level(k.id) != k.most())
            .flat_map(|k| k.saved_as.iter().copied())
            .collect()
    }

    /// `saved_hidden` for one reader: what its read scope leaves out
    /// (`ReadScope::without_saved`) and what the checks after a read refuse.
    /// Its own reports stay its own.
    pub fn hides_saved(&self, agent: Option<&str>) -> Option<SavedHidden> {
        let sources = self.saved_hidden();
        (!sources.is_empty()).then(|| SavedHidden {
            sources,
            agent: agent.filter(|a| agent_id_shaped(a)).map(String::from),
        })
    }

    /// Kind → level, every switched kind, as the owner's screens show it.
    pub fn levels(&self) -> BTreeMap<&'static str, &'static str> {
        switched_kinds().map(|k| (k.id, self.level(k.id))).collect()
    }

    /// The kinds said anything of, as they are kept.
    pub fn named(&self) -> BTreeMap<String, String> {
        self.levels.clone()
    }

    fn stored(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.levels)?)
    }

    /// How much it opens, for a tie between two nodes' rows.
    fn openness(&self) -> usize {
        switched_kinds().map(|k| k.rank(self.level(k.id))).sum()
    }
}

/* ————— the words ————— */

/// Every life area but health: the compartments of "everything but the
/// vault, except your health".
pub fn areas_but_health() -> Vec<String> {
    LIFE_AREAS
        .iter()
        .filter(|a| **a != "health")
        .map(|a| format!("area:{a}"))
        .collect()
}

fn is_all_but_health(c: &Clearance) -> bool {
    let held: BTreeSet<&str> = c.compartments.iter().map(String::as_str).collect();
    let areas = areas_but_health();
    c.memory == MemoryLevel::Compartments
        && held == areas.iter().map(String::as_str).collect::<BTreeSet<_>>()
}

/// "a, b and c".
pub fn and_list<S: AsRef<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [one] => one.as_ref().to_string(),
        [head @ .., last] => format!(
            "{} and {}",
            head.iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

/// A compartment in plain words.
fn part_words(label: &str) -> String {
    match label.split_once(':') {
        Some(("area", area)) => format!("your {area} life"),
        Some(("source", source)) => format!("what came from {source}"),
        Some(("project", project)) => format!("the project {project}"),
        _ => label.to_string(),
    }
}

/// One kind as an agent has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KindSeen {
    pub id: &'static str,
    pub name: &'static str,
    pub what: &'static str,
    /// What it gets, in effect: `off` also when its clearance leaves the
    /// switch nothing to show (`why`).
    pub level: &'static str,
    /// Where the switch stands.
    pub set: &'static str,
    /// The switch is on, and why it still shows nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    /// The owner said yes or no (false: never asked — it is off).
    pub decided: bool,
    /// The clearance decides it, not a switch.
    pub by_clearance: bool,
    /// Only part of it: which ("your work life").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<String>,
}

/// Why a kind that is on has nothing to show under this clearance: notes,
/// tasks and goals carry only a life area, and what is read in place has
/// none at all.
fn nothing_to_show(clearance: &Clearance, kind: &str) -> Option<&'static str> {
    let names = |what: &str| clearance.compartments.iter().any(|c| c.starts_with(what));
    match (kind, clearance.memory) {
        ("notes" | "tasks", MemoryLevel::Compartments) if !names("area:") => {
            Some("they have only a life area, and it is limited to sources or projects.")
        }
        ("origin", MemoryLevel::Compartments) if !names("source:") => Some(
            "they have no life area, so they show only to one that sees every memory, or \
             the source by name.",
        ),
        ("origin", MemoryLevel::None) => {
            Some("they have no life area, so they show only to one that sees every memory.")
        }
        _ => None,
    }
}

/// EVERY KIND AS THIS AGENT HAS IT — what every screen and text is made of.
pub fn kinds_seen(clearance: &Clearance, sees: &Sees) -> Vec<KindSeen> {
    let compartments = clearance.memory == MemoryLevel::Compartments;
    let parts = || {
        and_list(
            &clearance
                .compartments
                .iter()
                .map(|l| part_words(l))
                .collect::<Vec<_>>(),
        )
    };
    SEEN_KINDS
        .iter()
        .map(|k| {
            let on = |on: bool| if on { "on" } else { "off" };
            let (level, only) = match k.id {
                "memories" => (
                    on(clearance.memory == MemoryLevel::All
                        || (compartments && !clearance.compartments.is_empty())),
                    (compartments
                        && !clearance.compartments.is_empty()
                        && !is_all_but_health(clearance))
                    .then(parts),
                ),
                "health" => (
                    on(clearance.memory == MemoryLevel::All
                        || clearance.compartments.iter().any(|c| c == "area:health")),
                    None,
                ),
                id => (sees.level(id), None),
            };
            let why = (level != "off")
                .then(|| nothing_to_show(clearance, k.id))
                .flatten();
            KindSeen {
                id: k.id,
                name: k.name,
                what: k.what,
                level: if why.is_some() { "off" } else { level },
                set: level,
                why,
                decided: k.by_clearance || sees.decided(k.id),
                by_clearance: k.by_clearance,
                only,
            }
        })
        .collect()
}

const NONE_IN_BOTH: &str = "what may show in its channel and what it may read have none of them \
                            in common. Changing either of the two in Hearthloom helps.";

/// EVERY KIND WHERE TWO LIMITS HOLD AT ONCE, an agent's and its channel's,
/// with `sees` what both switched on: off where either leaves it nothing to
/// show, and where nothing of it can be in both. Which part of a kind that
/// is has no short name, so `only` isn't said.
pub fn kinds_in_both(one: &Clearance, other: &Clearance, sees: &Sees) -> Vec<KindSeen> {
    let all = (kinds_seen(one, sees).into_iter()).zip(kinds_seen(other, sees));
    all.map(|(mine, theirs)| {
        let k = if mine.level == "off" { mine } else { theirs };
        let apart = k.level != "off" && !meet(one, other, k.id);
        KindSeen {
            level: if apart { "off" } else { k.level },
            why: k.why.or(apart.then_some(NONE_IN_BOTH)),
            only: None,
            ..k
        }
    })
    .collect()
}

/// Can one thing of this kind be within both? A memory has one life area and
/// one source, and can belong to several projects.
fn meet(one: &Clearance, other: &Clearance, kind: &str) -> bool {
    // all it is limited to, None: no limit
    let limits = |c: &Clearance| match c.memory {
        MemoryLevel::All => None,
        MemoryLevel::Compartments => Some(c.compartments.clone()),
        // notes and tasks keep to these then
        MemoryLevel::None => Some(areas_but_health()),
    };
    let (Some(one), Some(other)) = (limits(one), limits(other)) else {
        return true;
    };
    let sort = |label: &str| label.split(':').next().unwrap_or_default().to_string();
    let share = |what: &str| one.iter().any(|a| sort(a) == what && other.contains(a));
    match kind {
        "memories" => (one.iter()).any(|a| {
            let fits = |b: &String| a == b || sort(a) != sort(b) || sort(a) == "project";
            other.iter().any(fits)
        }),
        "notes" | "tasks" => share("area"),
        "origin" => share("source"),
        _ => true,
    }
}

/// The names of what is off, as the label lists them: a kind on below its
/// most names what is missing.
fn missing(seen: &[KindSeen]) -> Vec<&'static str> {
    seen.iter()
        .filter_map(|k| match (k.id, k.level) {
            ("agents", "status") => Some("agents' reports"),
            (_, "off") => Some(k.name),
            _ => None,
        })
        .collect()
}

/// THE LABEL: what it can see in one line, always naming what is off.
/// "Everything but the vault" is said only when every kind is on.
pub fn sees_label(clearance: &Clearance, sees: &Sees) -> String {
    let seen = kinds_seen(clearance, sees);
    let whole = clearance.memory == MemoryLevel::All || is_all_but_health(clearance);
    if whole {
        let off = missing(&seen);
        return if off.is_empty() {
            "Everything but the vault".into()
        } else {
            format!("Everything but the vault, except {}", and_list(&off))
        };
    }
    let on: Vec<String> = seen
        .iter()
        .filter(|k| !k.by_clearance && k.level != "off")
        .map(|k| k.name.to_string())
        .collect();
    let off: Vec<&str> = missing(&seen)
        .into_iter()
        .filter(|n| !["memories", "your health"].contains(n))
        .collect();
    let no = if off.is_empty() {
        String::new()
    } else {
        format!("; not {}", and_list(&off))
    };
    match seen[0].only.as_deref() {
        Some(parts) if on.is_empty() => format!("Only memories of {parts}{no}"),
        Some(parts) => format!("Memories, {} — only of {parts}{no}", and_list(&on)),
        None if on.is_empty() => "Nothing from your record".into(),
        None => format!("No memories, only {}{no}", and_list(&on)),
    }
}

/* ————— the store ————— */

/// Of two stamped alike, does `incoming` win? The one that opens less does,
/// then the greater text — every node keeps the same one.
fn tie_wins(incoming: &str, held: &str) -> bool {
    let (i, h) = (
        Sees::from_stored(incoming).openness(),
        Sees::from_stored(held).openness(),
    );
    i < h || (i == h && incoming > held)
}

/// ITS OWN LAST-WRITER-WINS — the stop's rule (`stop_lww`): the policy, the
/// clearance, the charter and the stop beside it are never read or touched.
pub(crate) fn sees_lww(
    conn: &rusqlite::Connection,
    agent_id: &str,
    raw: &str,
    at: &str,
) -> Result<usize> {
    let held: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT sees, sees_at FROM governance WHERE id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((sees, held_at)) = held else {
        return Ok(0);
    };
    if !takes_stamp(at) {
        return Ok(0);
    }
    let held_at = held_at.filter(|h| valid_stamp(h));
    let newer = match (sees.as_deref(), held_at.as_deref()) {
        (Some(sees), Some(held_at)) => at > held_at || (at == held_at && tie_wins(raw, sees)),
        _ => true,
    };
    if !newer {
        return Ok(0);
    }
    Ok(conn.execute(
        "UPDATE governance SET sees = ?2, sees_at = ?3 WHERE id = ?1",
        rusqlite::params![agent_id, raw, at],
    )?)
}

impl Store {
    /// What this agent may see beside its memory. None stored: nothing was
    /// ever decided, so every kind is off.
    pub fn agent_sees(&self, agent_id: &str) -> Result<Sees> {
        Ok(self
            .agent_sees_stored(agent_id)?
            .map(|(raw, _)| Sees::from_stored(&raw))
            .unwrap_or_default())
    }

    /// As stored, with its own stamp — what a move carries.
    pub fn agent_sees_stored(&self, agent_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT sees, sees_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(raw), at)) => Some((raw, at.unwrap_or_default())),
            _ => None,
        })
    }

    /// The owner's change: the kinds `changes` names, over what is held (the
    /// others stay as they are), in one store operation.
    pub fn agent_sees_set(&self, actor: &Actor, agent_id: &str, changes: &Sees) -> Result<Sees> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("what it can see belongs to one agent"));
        }
        let known = self.agent(agent_id)?.is_some()
            || self
                .agent_directory()?
                .iter()
                .any(|(a, _, _)| a.id == agent_id);
        if !known {
            return Err(anyhow!("no such agent"));
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        governance_row_for(&tx, agent_id)?;
        let (held, held_at): (Option<String>, Option<String>) = tx.query_row(
            "SELECT sees, sees_at FROM governance WHERE id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let next = held
            .as_deref()
            .map(Sees::from_stored)
            .unwrap_or_default()
            .with(changes);
        let previous = held_at.filter(|p| valid_stamp(p)).unwrap_or_default();
        let at = super::repair::stamp_after(&previous);
        tx.execute(
            "UPDATE governance SET sees = ?2, sees_at = ?3 WHERE id = ?1",
            rusqlite::params![agent_id, next.stored()?, at],
        )?;
        super::journal_row(&tx, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &tx,
            actor,
            "sees_set",
            &format!("sees_set:{agent_id}:{at}"),
            &json!({"id": agent_id, "sees": next.levels}),
        )?;
        tx.commit()?;
        Ok(next)
    }

    /// Take one as stored on another node (a moved agent's bundle), by the
    /// agents leg's rule. Whether it was taken.
    pub fn agent_sees_adopt(
        &self,
        actor: &Actor,
        agent_id: &str,
        raw: &str,
        at: &str,
    ) -> Result<bool> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("what it can see belongs to one agent"));
        }
        let conn = self.lock();
        governance_row_for(&conn, agent_id)?;
        if sees_lww(&conn, agent_id, raw, at)? == 0 {
            return Ok(false);
        }
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "sees_adopted",
            &format!("sees_adopted:{agent_id}:{at}"),
            &json!({"id": agent_id, "sees": Sees::from_stored(raw).levels}),
        )?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sees(raw: Value) -> Sees {
        Sees::check(&raw).unwrap()
    }

    fn cleared(raw: Value) -> Clearance {
        Clearance::check(&raw).unwrap()
    }

    /// A NEW TABLE FAILS HERE until someone decides whether an agent may see
    /// what it holds, and as which kind.
    #[test]
    fn test_every_table_has_a_decision() {
        let store = Store::open_in_memory().unwrap();
        let mut held: BTreeSet<String> = {
            let conn = store.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT name FROM main.sqlite_master
                     WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                )
                .unwrap();
            let names = stmt.query_map([], |r| r.get(0)).unwrap();
            names.collect::<std::result::Result<_, _>>().unwrap()
        };
        // a full-text or vector table's own parts go with it
        let virtuals: Vec<String> = held.iter().map(|n| format!("{n}_")).collect();
        let parts = [
            "chunks", "config", "content", "data", "docsize", "idx", "info", "rowids",
        ];
        held.retain(|n| {
            !virtuals.iter().any(|v| {
                n.strip_prefix(v.as_str())
                    .is_some_and(|rest| parts.contains(&rest) || rest.starts_with("vector_chunks"))
            })
        });
        let mut decided = BTreeSet::new();
        for (kind, tables) in TABLE_KINDS {
            if let Kind(id) = kind {
                assert!(seen_kind(id).is_some(), "{id} is no kind");
            }
            for table in *tables {
                assert!(decided.insert(table.to_string()), "{table} decided twice");
            }
        }
        let missing: Vec<_> = held.difference(&decided).collect();
        assert!(
            missing.is_empty(),
            "decide in TABLE_KINDS what an agent may see of: {missing:?}"
        );
        let gone: Vec<_> = decided.difference(&held).collect();
        assert!(gone.is_empty(), "no such table any more: {gone:?}");
    }

    #[test]
    fn test_every_kind_has_its_words_and_starts_off() {
        let mut ids = BTreeSet::new();
        for k in SEEN_KINDS {
            assert!(ids.insert(k.id), "{} twice", k.id);
            assert!(!k.name.is_empty() && !k.what.is_empty(), "{}", k.id);
            assert_eq!(k.levels[0].id, "off", "{}", k.id);
            assert!(k.levels.len() > 1 && k.levels.iter().all(|l| !l.label.is_empty()));
        }
        assert!(Sees::everything().undecided().is_empty());
        assert!(switched_kinds().all(|k| Sees::everything().level(k.id) == k.most()));
        assert!(!Sees::nothing().any() && !Sees::default().any());
        assert_eq!(Sees::default().undecided().len(), switched_kinds().count());
    }

    /// IT FAILS CLOSED: a kind never decided, one this build doesn't know, a
    /// level it doesn't know and a row it can't read are all off.
    #[test]
    fn test_what_is_not_known_is_off() {
        let odd =
            Sees::from_stored(r#"{"notes":"on","tasks":"wide open","usage":1,"dreams":"on"}"#);
        assert!(odd.on("notes"));
        for kind in ["tasks", "usage", "agents", "dreams", "memories", ""] {
            assert!(!odd.on(kind), "{kind}");
            assert!(!odd.reaches(kind, "on"), "{kind}");
        }
        for raw in ["", "not json", "[]", "true"] {
            let s = Sees::from_stored(raw);
            assert!(!s.any(), "{raw:?}");
            assert!(s.hides_saved(None).is_some(), "saved copies too: {raw:?}");
        }
        assert!(Sees::check(&json!({"dreams": "on"})).is_err());
        assert!(Sees::check(&json!({"memories": "on"})).is_err());
        assert!(Sees::check(&json!({"notes": "reports"})).is_err());
        assert!(Sees::check(&json!("everything")).is_err());
        // a newer build's kind survives a change made here
        let kept = odd.with(&sees(json!({"notes": "off"})));
        assert!(kept.stored().unwrap().contains("dreams"));
        // levels hold what the one below does
        let status = sees(json!({"agents": "status"}));
        assert!(status.reaches("agents", "status") && !status.reaches("agents", "reports"));
        assert!(sees(json!({"agents": true})).reaches("agents", "status"));
    }

    /// TWO READERS' KINDS JOINED: never more than either shows, and what one
    /// of them said no to stays hidden in its saved copies too.
    #[test]
    fn test_what_two_show_is_the_less_of_each() {
        let a = sees(json!({"notes": "on", "tasks": "on", "agents": "reports", "usage": "on"}));
        let b = sees(json!({"notes": "on", "tasks": "off", "agents": "status", "origin": "on"}));
        for both in [a.and(&b), b.and(&a)] {
            assert_eq!(both.level("notes"), "on");
            assert_eq!(both.level("agents"), "status");
            for off in ["tasks", "origin", "usage"] {
                assert!(!both.on(off), "{off}");
            }
            // a yes of one alone decides nothing, so hides nothing
            assert!(both.decided("tasks") && !both.decided("usage") && !both.decided("origin"));
            let hidden = both.hides_saved(None).unwrap().sources;
            assert_eq!(hidden, ["desk", "agent"]);
            let asked = both.with_kind_of("agents", &a);
            assert_eq!(asked.level("agents"), "reports");
            assert!(!asked
                .with_kind_of("agents", &Sees::default())
                .decided("agents"));
        }
        // one that can't be read opens nothing, and hides the copies
        let odd = Sees::from_stored("not json");
        for both in [Sees::everything().and(&odd), odd.and(&Sees::everything())] {
            assert!(!both.any());
            assert_eq!(both.hides_saved(None), Sees::nothing().hides_saved(None));
        }
        assert!(!Sees::default().and(&Sees::everything()).any());
        assert_eq!(
            Sees::default().and(&Sees::everything()).hides_saved(None),
            None
        );
    }

    /// THE LABEL NAMES WHAT IS OFF, and says "everything but the vault"
    /// alone only when every kind is on.
    #[test]
    fn test_the_label_names_what_is_off() {
        let all = Clearance::all();
        let but_health = cleared(json!({
            "memory": "compartments", "compartments": areas_but_health()}));
        let everything = Sees::everything();
        let without = |raw: Value| everything.clone().with(&sees(raw));
        for (clearance, sees, says) in [
            (&all, everything.clone(), "Everything but the vault"),
            (
                &all,
                without(json!({"notes": "off", "tasks": "off"})),
                "Everything but the vault, except notes and tasks and goals",
            ),
            (
                &all,
                without(json!({"agents": "status"})),
                "Everything but the vault, except agents' reports",
            ),
            (
                &all,
                Sees::default(),
                "Everything but the vault, except notes, tasks and goals, agents and their jobs, \
                 sources read in place and AI usage and cost",
            ),
            (
                &but_health,
                everything.clone(),
                "Everything but the vault, except your health and sources read in place",
            ),
            (
                &Clearance::nothing(),
                Sees::default(),
                "Nothing from your record",
            ),
        ] {
            assert_eq!(sees_label(clearance, &sees), says);
        }
        // for every way the switches can stand: the bare label only with
        // every kind on, else each missing one named
        for k in switched_kinds() {
            for level in k.levels {
                let s = without(json!({k.id: level.id}));
                let label = sees_label(&all, &s);
                assert_eq!(
                    label == "Everything but the vault",
                    level.id == k.most(),
                    "{label}"
                );
            }
        }
        let part = cleared(json!({"memory": "compartments", "compartments": ["area:work"]}));
        let label = sees_label(&part, &sees(json!({"tasks": "on"})));
        assert!(label.contains("only of your work life"), "{label}");
        assert!(label.contains("not notes"), "{label}");
    }

    #[test]
    fn test_a_switch_that_can_show_nothing_says_why() {
        let one = cleared(json!({"memory": "compartments", "compartments": ["source:pressbook"]}));
        let seen = kinds_seen(&one, &Sees::everything());
        let of = |id: &str| seen.iter().find(|k| k.id == id).unwrap();
        assert_eq!((of("notes").level, of("notes").set), ("off", "on"));
        assert!(of("notes").why.is_some());
        assert_eq!(of("origin").level, "on", "its source is named");
        assert_eq!(of("usage").level, "on");
    }

    /// Under two limits a kind is on only where something of it can be within
    /// both, whichever of the two comes first.
    #[test]
    fn test_two_limits_show_only_what_can_be_in_both() {
        let to = |parts: &[&str]| cleared(json!({"memory": "compartments", "compartments": parts}));
        let work = to(&["area:work"]);
        for (one, other, on) in [
            (&work, &work, vec!["memories", "notes", "tasks"]),
            (&work, &to(&["area:family"]), vec![]),
            (&work, &to(&["source:pressbook"]), vec!["memories"]),
            (&to(&["source:git"]), &to(&["source:pressbook"]), vec![]),
            (
                &to(&["source:git", "area:family"]),
                &to(&["source:git", "area:health"]),
                vec!["memories", "origin"],
            ),
            (
                &to(&["project:Pier"]),
                &to(&["project:Quay"]),
                vec!["memories"],
            ),
            (
                &Clearance::all(),
                &to(&["area:health"]),
                vec!["memories", "health", "notes", "tasks"],
            ),
            (&Clearance::nothing(), &work, vec!["notes", "tasks"]),
            (&Clearance::nothing(), &to(&["area:health"]), vec![]),
        ] {
            for (one, other) in [(one, other), (other, one)] {
                let seen = kinds_in_both(one, other, &Sees::everything());
                let shown = seen.iter().filter(|k| k.level != "off").map(|k| k.id);
                let shown: Vec<&str> = shown.filter(|k| !["agents", "usage"].contains(k)).collect();
                assert_eq!(shown, on, "{one:?} {other:?}");
                assert_eq!(seen.len(), SEEN_KINDS.len());
            }
        }
        let seen = kinds_in_both(&work, &to(&["area:family"]), &Sees::everything());
        let of = |id: &str| seen.iter().find(|k| k.id == id).unwrap();
        assert_eq!(
            (of("notes").why, of("notes").set),
            (Some(NONE_IN_BOTH), "on")
        );
        assert_eq!(of("memories").why, Some(NONE_IN_BOTH));
        // switched off is no matter of the limits
        let seen = kinds_in_both(&work, &to(&["area:family"]), &Sees::nothing());
        assert!(seen
            .iter()
            .filter(|k| !k.by_clearance)
            .all(|k| k.why.is_none()));
    }

    /// ITS OWN LAST-WRITER-WINS, like the stop's: newer wins, a tie goes to
    /// the one that opens less, a stamp no node takes changes nothing, and
    /// the clearance beside it is never touched.
    #[test]
    fn test_the_later_choice_wins_and_a_tie_opens_less() {
        let s = Store::open_in_memory().unwrap();
        let conn = s.lock();
        conn.execute(
            "INSERT INTO governance (id, policy, updated_at, clearance)
             VALUES ('ag_x', '{}', '2026-01-01T00:00:00Z', '{\"memory\":\"none\"}')",
            [],
        )
        .unwrap();
        let (open, shut) = (r#"{"notes":"on"}"#, r#"{"notes":"off"}"#);
        let lww = |raw, at| sees_lww(&conn, "ag_x", raw, at).unwrap();
        assert_eq!(lww(open, "2026-01-02T00:00:00Z"), 1);
        assert_eq!(lww(shut, "2026-01-01T00:00:00Z"), 0, "older");
        assert_eq!(lww(shut, "2026-01-02T00:00:00Z"), 1, "a tie opens less");
        assert_eq!(lww(open, "2026-01-02T00:00:00Z"), 0);
        for bad in ["9999-12-31T23:59:59Z", "zzzz", ""] {
            assert_eq!(lww(open, bad), 0, "{bad:?}");
        }
        assert_eq!(
            sees_lww(&conn, "ag_none", open, "2026-01-02T00:00:00Z").unwrap(),
            0
        );
        let clearance: String = conn
            .query_row(
                "SELECT clearance FROM governance WHERE id='ag_x'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(clearance, r#"{"memory":"none"}"#);
    }

    /// It travels on the agents leg both ways, and AN OLDER NODE'S ROW —
    /// which has no such field — opens and closes nothing.
    #[test]
    fn test_what_an_agent_sees_syncs_and_an_older_row_changes_nothing() {
        let (a, b) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let owner = Actor::new("human:dashboard");
        let agent = a
            .save_agent(
                &owner,
                None,
                &crate::store::AgentIn {
                    name: "Quill".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: Some(true),
                },
            )
            .unwrap();
        a.publish_agent_here(&agent, "node_a", "A", false, false)
            .unwrap();
        assert!(!a.agent_sees(&agent.id).unwrap().any(), "a new agent: off");
        a.agent_sees_set(&owner, &agent.id, &sees(json!({"notes": "on"})))
            .unwrap();
        let held = a
            .agent_sees_set(&owner, &agent.id, &sees(json!({"usage": "off"})))
            .unwrap();
        assert!(held.on("notes"), "a change names only its own kinds");
        assert!(held.decided("usage") && !held.decided("tasks"));

        let mut batch = a.agents_sync_export("").unwrap();
        b.agents_sync_apply(&batch).unwrap();
        assert_eq!(b.agent_sees(&agent.id).unwrap(), held);
        // the same row from a node that has no such columns, stamped later
        for row in batch["governance"].as_array_mut().unwrap() {
            let row = row.as_object_mut().unwrap();
            row.remove("sees");
            row.remove("sees_at");
            row.insert("updated_at".into(), json!("2030-01-01T00:00:00Z"));
        }
        b.agents_sync_apply(&batch).unwrap();
        assert_eq!(b.agent_sees(&agent.id).unwrap(), held);
        assert!(a
            .agent_sees_set(&owner, "global", &Sees::everything())
            .is_err());
        assert!(a
            .agent_sees_set(&owner, "ag_nobody", &Sees::everything())
            .is_err());
    }

    /// OFF HIDES THE SAVED COPIES TOO — of a kind the owner turned off, never
    /// of one nobody asked about yet, and never the agent's own reports.
    #[test]
    fn test_off_hides_the_saved_copies() {
        use crate::ingest::{EpisodeDraft, IngestBatch};
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::Home::at(tmp.path().to_path_buf());
        home.init().unwrap();
        let s = Store::open(&home.db_path()).unwrap();
        let draft = |source: &str| EpisodeDraft {
            source: source.into(),
            source_ref: "r1".into(),
            kind: "note".into(),
            title: format!("lantern {source}"),
            body: "lantern".into(),
            event_time: crate::EventTime::unknown(),
            trust: "self".into(),
            scope: Some("work".into()),
            entities: vec![],
            edges: vec![],
        };
        s.apply_batch(
            &home,
            &IngestBatch {
                actor: "adapter:test".into(),
                session_id: None,
                episodes: ["notes", "desk", "agent", "fieldnotes"].map(draft).to_vec(),
            },
        )
        .unwrap();
        let reads = |sees: &Sees| {
            let _scope = crate::store::ReadScope::new("agent:x", None)
                .without_saved(sees, Some("ag_x"))
                .enter();
            let mut found: Vec<String> = s
                .search_hybrid("lantern", None, 10)
                .unwrap()
                .into_iter()
                .map(|h| h.source)
                .collect();
            found.sort();
            for source in ["notes", "desk", "agent", "fieldnotes"] {
                let id = crate::ids::episode_id(source, "r1");
                assert_eq!(
                    s.episode(&id).unwrap().is_some(),
                    found.iter().any(|f| f == source),
                    "by id as by search: {source}"
                );
            }
            found
        };
        let every = ["agent", "desk", "fieldnotes", "notes"];
        assert_eq!(reads(&Sees::default()), every, "not decided: as before");
        assert_eq!(reads(&Sees::everything()), every);
        assert_eq!(
            reads(&sees(json!({"notes": "off"}))),
            ["agent", "desk", "fieldnotes"]
        );
        assert_eq!(
            reads(&sees(json!({"agents": "status"}))),
            ["desk", "fieldnotes", "notes"],
            "reports are off"
        );
        assert_eq!(reads(&Sees::nothing()), ["fieldnotes"]);
    }

    /// The migration adds its columns to a file of any earlier version, and
    /// running it again changes nothing.
    #[test]
    fn test_the_migration_is_additive_and_runs_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("h.db");
        let set = r#"{"notes":"on"}"#;
        {
            let s = Store::open(&path).unwrap();
            let conn = s.lock();
            conn.execute_batch(
                "ALTER TABLE governance DROP COLUMN sees;
                 ALTER TABLE governance DROP COLUMN sees_at;
                 INSERT INTO governance (id, policy, updated_at)
                 VALUES ('ag_x', '{}', '2026-01-01T00:00:00Z');
                 PRAGMA user_version = 86;",
            )
            .unwrap();
        }
        {
            let s = Store::open(&path).unwrap();
            assert_eq!(
                s.agent_sees("ag_x").unwrap(),
                Sees::default(),
                "nothing widened"
            );
            let conn = s.lock();
            sees_lww(&conn, "ag_x", set, "2026-01-02T00:00:00Z").unwrap();
            conn.execute_batch("PRAGMA user_version = 86;").unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert!(s.agent_sees("ag_x").unwrap().on("notes"), "kept");
    }
}
