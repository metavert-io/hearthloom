//! Agent CLEARANCE and content LABELS (v74) — the foundation agent
//! orchestration builds on.
//!
//! - A CLEARANCE per agent, beside its policy override (`governance`):
//!   `memory` — `all` (no compartment limit), `compartments` (a list, as
//!   in `compartments.rs`) or `none` (no memory at all: the agent is still
//!   orchestrated, but gets no key and only the owner's own words);
//!   `talk` — who it may message (agents, and `owner`); `boards` — the
//!   boards it may read and write (both empty by default; v79, store
//!   `coordination.rs`). Synced and
//!   journaled with the policy row. THE VAULT NEVER REACHES AN AGENT, at
//!   any level: an agent's key can't unlock, and the flow check refuses
//!   private content whatever the clearance.
//! - A NEW AGENT STARTS WITH NO MEMORY (v77): `none` is stored when it is
//!   made (`start_with_no_memory`, the oldest stamp, so any clearance the
//!   owner sets wins), and an agent with no clearance stored reads as
//!   none. The agents a node hosted when it upgraded keep what they read
//!   then (`keep_hosted_agents_clearance`) — never one it knew only from
//!   the directory, whose host decides (the "Ask may use" rule, v75).
//! - A LABEL on content moving toward an agent (`ContentLabel`): the
//!   compartment(s) it came from (area, source, Projects), who wrote it
//!   (the recorded writer — `episode_origin`, a note's writer), and
//!   whether outside text reached it (`not_owners_words_sql` and the
//!   owner's "this source is mine" list). Computed from what the record
//!   already holds, when asked — never stored per row.
//! - THE FLOW CHECK (`flow_check`): the one function that decides whether
//!   content with given labels may reach a given agent, by a given
//!   channel — the agent's own reads, a brief, a message from another
//!   agent, or a board entry (v79). An agent's own words carry the
//!   clearance it wrote under (`ContentLabel::agent_wrote`): a
//!   compartment-limited reader takes them only from a writer cleared for
//!   no more than it is. An agent's key enters
//!   the same clearance as a compartment filter (`ResolvedClearance::
//!   read_access`), whose SQL is the set form of the same rule.
//!
//! Everything fails closed: a stored clearance that can't be read is
//! `none`, an unknown compartment is dropped, content whose area isn't
//! known never reaches a compartment-limited agent.

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::compartments::{check_compartments, Compartment, CompartmentFilter};
use super::given_note::{GivenStands, GIVEN_NOTE};
use super::notes::NoteWriter;
use super::{record_mutation, Actor, Store};

/// The kind of label the owner's own words carry (their question, earlier
/// questions of the same conversation). The one kind every clearance,
/// `none` included, lets through.
pub const OWNER_WORDS: &str = "owner_words";

/// The kind of label the text of a recipe from an installed ember carries
/// (0.5.102): its publisher's words, fixed by the content hash the owner
/// adopted it at. It holds nothing of the owner's record, so every
/// clearance lets it through as it does the owner's words — but a task
/// carrying it is TAINTED (its publisher's words, not the owner's), which
/// the label never decides: `decide`'s taint rule does. Never the vault.
/// An older node reads it as record content and fails closed.
pub const PACKAGE_WORDS: &str = "package_words";

/// The kind of label record content with no id to label carries (a raw
/// query, graph names, a result cut short): it can't be read again later.
const UNLABELED: &str = "unlabeled";

/// The kind of label what Ask read through a VIRTUAL-SOURCE handle carries
/// (`vsearch`, `vfetch`, `vquery` — archived mail, the `gmail` source,
/// HearthFS and other mounts, a numeric sidecar, on this node or another):
/// read in place, never through ingest, so its privacy is judged only as it
/// is read (`virtual_source::*_for_viewer`) and a privacy rule added later
/// can't be checked against it again. No brief carries it, whatever the
/// clearance.
pub const READ_IN_PLACE: &str = "read_in_place";

/// What an earlier build (v74–v76) wrote as the description of a
/// virtual-source read, on a label of kind `outside`: such a label, kept on
/// a task an older node made, is read again as `READ_IN_PLACE`
/// (`labels_read_again`).
const LEGACY_IN_PLACE_PREFIX: &str = "a mounted source (";

/// How much of the record an agent may read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryLevel {
    /// No compartment limit (never the vault).
    All,
    /// Only what its compartments admit.
    Compartments,
    /// Nothing: no key, and briefs carry only the owner's own words. The
    /// default (v77): where a new agent starts until the owner raises it,
    /// and what an agent with no clearance stored reads as. Agents a node
    /// hosted when it upgraded keep what they had (`keep_hosted_agents_
    /// clearance`).
    #[default]
    None,
}

/// One agent's clearance.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Clearance {
    pub memory: MemoryLevel,
    /// The compartments `memory: compartments` admits (canonical labels).
    #[serde(default)]
    pub compartments: Vec<String>,
    /// ITS TALK LIST (v79, store `coordination.rs`): who it may send
    /// messages to — agent ids, and `owner` (`TALK_OWNER`) for the owner.
    /// Empty by default; a send to anyone else is refused and recorded.
    #[serde(default)]
    pub talk: Vec<String>,
    /// The boards it may read and write, by name (v79): a board shows to it
    /// only when this names it AND it is cleared for the board's
    /// compartment (`board_check`).
    #[serde(default)]
    pub boards: Vec<String>,
}

const MAX_LIST: usize = 64;

/// The talk-list entry that lets an agent message the owner.
pub const TALK_OWNER: &str = "owner";

/// Can this name sit on a talk list: an agent id, or the owner?
pub fn talk_shaped(name: &str) -> bool {
    name == TALK_OWNER || agent_id_shaped(name)
}

/// THE agent-id shape: `ag_` and at least one more character, at most 80,
/// letters, digits and `_` only. Every check of an agent id uses it (a
/// clearance, its `talk` list, a key's `grants.agent`).
pub fn agent_id_shaped(id: &str) -> bool {
    id.starts_with("ag_")
        && (4..=80).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// THE board-name shape: lowercase letters, digits, `-` and `_`, starting
/// with a letter or digit, at most 64 — a clearance's `boards` and a board
/// note's name (v79) both use it.
pub fn board_shaped(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Clearance {
    /// No memory, no one to talk to, no boards — where a new agent starts,
    /// what an agent with no clearance stored reads as, and what a stored
    /// clearance that can't be read means.
    pub fn nothing() -> Self {
        Clearance {
            memory: MemoryLevel::None,
            ..Default::default()
        }
    }

    /// The whole record but the vault, no one to talk to, no boards — what
    /// an agent could read before clearances existed, and what an agent a
    /// node hosted when it upgraded to v77 keeps when none was set.
    pub fn all() -> Self {
        Clearance {
            memory: MemoryLevel::All,
            ..Default::default()
        }
    }

    /// A stored clearance. Fails closed: one that doesn't parse is
    /// `nothing()`; entries this build can't read are dropped (a list of
    /// compartments that keeps none admits nothing).
    pub fn from_stored(raw: &str) -> Self {
        Self::read_stored(raw).unwrap_or_else(Clearance::nothing)
    }

    /// A stored clearance this build can read (entries it can't read
    /// dropped, as `from_stored`), or None when it doesn't parse at all —
    /// a newer node's form, say. Reads use `from_stored` (none, failing
    /// closed); only what can't be undone (taking a key away) asks this.
    pub fn read_stored(raw: &str) -> Option<Self> {
        let Ok(mut c) = serde_json::from_str::<Clearance>(raw) else {
            return None;
        };
        c.compartments = c
            .compartments
            .iter()
            .filter_map(|l| Compartment::parse(l).map(|c| c.label()))
            .collect();
        if c.memory != MemoryLevel::Compartments {
            c.compartments.clear();
        }
        c.talk.retain(|a| talk_shaped(a));
        c.boards.retain(|b| board_shaped(b));
        Some(c)
    }

    /// The owner's input, checked strictly: an unknown level, compartment,
    /// agent or board is refused with its name.
    pub fn check(raw: &Value) -> Result<Clearance> {
        let memory = match raw.get("memory").and_then(|m| m.as_str()) {
            Some("all") => MemoryLevel::All,
            Some("compartments") => MemoryLevel::Compartments,
            Some("none") => MemoryLevel::None,
            Some(other) => {
                return Err(anyhow!(
                    "memory must be all, compartments or none (not {other:?})"
                ))
            }
            None => {
                return Err(anyhow!(
                    "say what memory it may read: all, compartments or none"
                ))
            }
        };
        let list = |key: &str| -> Result<Vec<String>> {
            match raw.get(key) {
                None | Some(Value::Null) => Ok(Vec::new()),
                Some(Value::Array(items)) => {
                    if items.len() > MAX_LIST {
                        return Err(anyhow!("at most {MAX_LIST} {key}"));
                    }
                    items
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .map(|s| s.trim().to_string())
                                .ok_or_else(|| anyhow!("{key} must be a list of names"))
                        })
                        .collect()
                }
                Some(_) => Err(anyhow!("{key} must be a list")),
            }
        };
        let compartments = list("compartments")?;
        let compartments = match memory {
            MemoryLevel::Compartments => check_compartments(&compartments)?,
            _ if !compartments.is_empty() => {
                return Err(anyhow!("compartments are only for memory: compartments"))
            }
            _ => Vec::new(),
        };
        let mut talk = list("talk")?;
        if let Some(bad) = talk.iter().find(|a| !talk_shaped(a)) {
            return Err(anyhow!(
                "{bad:?} isn't an agent id (ag_…) or {TALK_OWNER:?}"
            ));
        }
        talk.sort();
        talk.dedup();
        let mut boards = list("boards")?;
        if let Some(bad) = boards.iter().find(|b| !board_shaped(b)) {
            return Err(anyhow!(
                "{bad:?} isn't a board name (lowercase letters, digits, - and _)"
            ));
        }
        boards.sort();
        boards.dedup();
        Ok(Clearance {
            memory,
            compartments,
            talk,
            boards,
        })
    }

    /// One plain sentence about what this clearance lets through (the
    /// Agents page and the CLI say it the same way).
    pub fn describe(&self) -> String {
        match self.memory {
            MemoryLevel::All => "reads every memory except what's in the vault".to_string(),
            MemoryLevel::Compartments => format!(
                "reads only {} — never the vault",
                if self.compartments.is_empty() {
                    "nothing (no compartment it names is known)".to_string()
                } else {
                    self.compartments.join(", ")
                }
            ),
            MemoryLevel::None => {
                "reads no memories; its tasks carry only your own words".to_string()
            }
        }
    }
}

/// What an agent's key reads under.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadAccess {
    /// Nothing: the key is refused (and none is minted).
    Nothing,
    /// The whole record but the vault.
    Everything,
    /// What the filter admits.
    Within(CompartmentFilter),
}

/// A clearance with its compartments resolved against this node's graph
/// (Projects are entity ids). Made by `Store::resolve_clearance`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedClearance {
    pub agent_id: String,
    pub clearance: Clearance,
    pub filter: Option<CompartmentFilter>,
}

impl ResolvedClearance {
    /// What the agent's own key reads under — the set form of
    /// `flow_check(…, Channel::Read)`.
    pub fn read_access(&self) -> ReadAccess {
        match self.clearance.memory {
            MemoryLevel::None => ReadAccess::Nothing,
            MemoryLevel::All => ReadAccess::Everything,
            MemoryLevel::Compartments => {
                ReadAccess::Within(self.filter.clone().unwrap_or_default())
            }
        }
    }
}

/// Where content is going.
#[derive(Debug, Clone, Copy)]
pub enum Channel<'a> {
    /// The agent's own key reads the record (MCP, the memory routes).
    Read,
    /// A task's brief, written for the agent when Ask hands work on.
    Brief,
    /// A message from another agent (v79, store `coordination.rs`): the
    /// sender's `talk` must name this agent, and the content must suit this
    /// agent.
    Message { sender: &'a ResolvedClearance },
    /// An entry on a board (v79): this agent's `boards` must name it, and
    /// the content must suit this agent. (Whether it may see the board at
    /// all — its compartment — is `board_check`.)
    Board { board: &'a str },
}

/// The kind of label an agent's own words carry (a message it sent, an
/// entry it wrote on a board — v79): not the owner's words, and bounded by
/// what the agent could read when it wrote them (`written_under`).
pub const AGENT_WORDS: &str = "agent_words";

/// The kind of label WHAT A BOARD HOLDS carries (v79): its text and its
/// entries, read by an agent through the board (`ContentLabel::board_read`)
/// or by Ask as the board's note (`note_labels`). A board belongs to ONE
/// compartment and is seen only by the agents whose clearance names it
/// (`board_check`), which no memory's area, source or Project can say — so
/// whatever carries this label reaches only a reader cleared for that board
/// (`flow_check`), and never a summary filed where agents read (no area
/// clears for a board: `summary_area` files it in the vault). Recorded on
/// the reading task beside its taint labels, without tainting it, so what
/// the agent writes next carries it.
pub const BOARD_WORDS: &str = "board";

/// The kind of label WORDS TAKEN FROM A LINE OF THE MESSAGE LOG carry (v88,
/// store `agent_log.rs`), beside what the line itself carries: the line's id,
/// so whoever keeps the words asks again whether it may still be read — its
/// run, report and to-do can move into the vault after it was read. Read
/// again, a line put away, or no longer kept, is `private`
/// (`Store::labels_read_again`).
pub const LOG_WORDS: &str = "agent_log";

/// What an agent was cleared for when it wrote something: its memory level
/// and, for `compartments`, the compartments (canonical labels). What it
/// wrote can carry no more of the record than that.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WrittenUnder {
    pub memory: MemoryLevel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compartments: Vec<String>,
}

/// A content label: where something came from, who wrote it, whether
/// outside text reached it. No content — safe to keep on a task or an ask
/// and to show the owner.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContentLabel {
    /// `episode` | `note` | `entity` | `owner_words` | `outside` (read from outside
    /// the record: a web page, another tool, a friend's Hearthloom) |
    /// `read_in_place` (read through a virtual-source handle: archived
    /// mail, the `gmail` source, a mount — never in a brief) | `unlabeled`
    /// (record content with no id to label, e.g. a raw query) | `ask` (what
    /// Ask's model wrote) | `agent_words` (what an agent wrote: a message,
    /// a board entry — v79, `AGENT_WORDS`).
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Its life area (`scope`); None = not known. `private` = the vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The Project entities it is linked to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// Who wrote it: the recorded writer (`adapter:imessage`,
    /// `human:dashboard`, `agent:key:…`), `owner` / `agent` / `imported`
    /// for a note; None = not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer: Option<String>,
    /// Words that aren't the owner's reached it.
    #[serde(default)]
    pub outside: bool,
    /// It was read while the reader's vault was locked: whatever its
    /// area, it isn't private.
    #[serde(default)]
    pub locked: bool,
    /// A short description for outside reads ("a web page (…)"); never
    /// content of the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// The agent whose report this memory is: source `agent`, its recorded
    /// origin naming one of that agent's tasks (only the daemon records a
    /// task, `record_outcome`). None for anything else. An agent's own
    /// reports are in its compartment (`CompartmentFilter::admits`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_of: Option<String>,
    /// Which clearance the run that wrote that report started under, on the
    /// node that started it (`agent_tasks.clearance_at`, its stamp and a
    /// hash of its value — `clearance_identity`): its
    /// own reports count only from runs started under the clearance the
    /// agent holds now — never by when the run started (a node that hadn't
    /// heard of a narrowing starts runs under the old clearance after it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_clearance_at: Option<String>,
    /// For an agent's own words (`AGENT_WORDS`): what it was cleared for
    /// when it wrote them. A compartment-limited reader takes them only
    /// when that is no wider than its own clearance (`flow_check`). None
    /// on such a label = not known: no compartment-limited reader takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_under: Option<WrittenUnder>,
    /// For what a board holds (`BOARD_WORDS`): the board's name — what a
    /// clearance's `boards` names. None on such a label: no reader takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    /// For what a board holds (`BOARD_WORDS`): the board's ONE compartment
    /// (a canonical label), which its reader must be cleared for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compartment: Option<String>,
}

impl ContentLabel {
    /// What an agent wrote (a message, a board entry), labelled with the
    /// clearance it wrote under: outside text (never the owner's words),
    /// written with the vault shut (an agent's key never opens it).
    pub fn agent_wrote(agent_id: &str, agent_name: &str, clearance: &Clearance) -> Self {
        ContentLabel {
            kind: AGENT_WORDS.into(),
            writer: Some(format!("agent:{agent_id}")),
            outside: true,
            locked: true,
            what: Some(clip(&format!("what the agent {agent_name} wrote"))),
            written_under: Some(WrittenUnder {
                memory: clearance.memory,
                compartments: if clearance.memory == MemoryLevel::Compartments {
                    clearance.compartments.clone()
                } else {
                    Vec::new()
                },
            }),
            ..Default::default()
        }
    }

    /// Written in a run that started under a clearance its agent no longer
    /// holds: which one isn't known, so no compartment-limited reader takes it.
    pub fn under_another_clearance(mut self, agent_name: &str) -> Self {
        self.written_under = None;
        self.what = Some(clip(&format!(
            "what the agent {agent_name} wrote in a task started under another clearance"
        )));
        self
    }

    /// What a board holds (`BOARD_WORDS`): the board note `id`, named `name`,
    /// of compartment `compartment` and life area `area` — read by an agent
    /// with the vault shut (no board in the vault reaches one). Not outside
    /// text by itself (the board's own text is the owner's; an agent's entry
    /// carries its writer's label beside it): reading it taints nothing, but
    /// whatever carries it reaches only a reader cleared for the board.
    pub fn board_read(id: &str, name: &str, compartment: &str, area: &str) -> Self {
        ContentLabel {
            kind: BOARD_WORDS.into(),
            id: Some(id.into()),
            area: Some(area.into()),
            locked: true,
            what: Some(clip(&format!("what the board {name} holds"))),
            board: Some(name.into()),
            compartment: Some(compartment.into()),
            ..Default::default()
        }
    }

    /// Words taken from the line `id` of the message log (`LOG_WORDS`).
    pub fn log_line(id: &str) -> Self {
        ContentLabel {
            kind: LOG_WORDS.into(),
            id: Some(id.into()),
            outside: true,
            locked: true,
            what: Some("what an agent told you".into()),
            ..Default::default()
        }
    }

    /// May a viewer whose vault is shut read what carries this? Nothing in
    /// the vault, and nothing read with a vault open that can't be told apart
    /// from it (`flow_check`'s rule for `all`).
    pub fn open_while_locked(&self) -> bool {
        self.area.as_deref() != Some("private")
            && (self.kind == OWNER_WORDS || self.area.is_some() || self.locked)
    }

    /// The owner's own words (a question they asked), kept WHOLE: a brief
    /// cut back at dispatch is rebuilt from these labels, and must carry
    /// each of the owner's turns as the brief written at the ask did.
    pub fn owner_words(what: &str) -> Self {
        ContentLabel {
            kind: OWNER_WORDS.into(),
            writer: Some("owner".into()),
            what: Some(what.trim().to_string()),
            ..Default::default()
        }
    }

    /// A note: its area and who wrote it, outside text unless the owner did.
    pub fn note(id: &str, area: &str, writer: NoteWriter) -> Self {
        ContentLabel {
            kind: "note".into(),
            id: Some(id.into()),
            area: Some(area.into()),
            writer: Some(
                match writer {
                    NoteWriter::Owner => "owner",
                    NoteWriter::Agent => "agent",
                    NoteWriter::Imported => "imported",
                }
                .into(),
            ),
            outside: writer != NoteWriter::Owner,
            ..Default::default()
        }
    }

    /// The fixed text of an adopted recipe from an installed ember:
    /// `ember@version`, and the hash it was adopted at.
    pub fn package_words(ember: &str, digest: &str) -> Self {
        ContentLabel {
            kind: PACKAGE_WORDS.into(),
            writer: Some(format!("ember:{ember}")),
            what: Some(clip(&format!("a recipe from the ember {ember} ({digest})"))),
            ..Default::default()
        }
    }

    /// Something read from outside the record.
    pub fn outside(what: &str, locked: bool) -> Self {
        ContentLabel {
            kind: "outside".into(),
            outside: true,
            locked,
            what: Some(clip(what)),
            ..Default::default()
        }
    }

    /// What Ask read through a virtual-source handle (`source` is the name
    /// it was read under): outside text, area unknown, and never in a brief
    /// (`READ_IN_PLACE`).
    pub fn read_in_place(source: &str, locked: bool) -> Self {
        ContentLabel {
            kind: READ_IN_PLACE.into(),
            outside: true,
            locked,
            what: Some(clip(&format!("mail or files read in place ({source})"))),
            ..Default::default()
        }
    }

    /// Is this what Ask read through a virtual-source handle — this
    /// build's label, or the one an earlier build wrote for it?
    pub fn is_read_in_place(&self) -> bool {
        self.kind == READ_IN_PLACE
            || (self.kind == "outside"
                && self.id.is_none()
                && self
                    .what
                    .as_deref()
                    .is_some_and(|w| w.starts_with(LEGACY_IN_PLACE_PREFIX)))
    }

    /// Record content read with no id to label it (fail closed: its area
    /// and its writer are unknown).
    pub fn unlabeled(what: &str, locked: bool) -> Self {
        ContentLabel {
            kind: UNLABELED.into(),
            outside: true,
            locked,
            what: Some(clip(what)),
            ..Default::default()
        }
    }

    /// Text Ask's model wrote (a brief): not the owner's words, and its
    /// area is that of whatever it read.
    pub fn ask_wrote(locked: bool) -> Self {
        ContentLabel {
            kind: "ask".into(),
            writer: Some("hearthloom:ask".into()),
            locked,
            what: Some("what Ask wrote".into()),
            ..Default::default()
        }
    }

    /// A few words about it, for a refusal — never its content.
    pub fn describe(&self) -> String {
        let mut out = match self.kind.as_str() {
            OWNER_WORDS => "your own words".to_string(),
            PACKAGE_WORDS => "an adopted recipe's text".to_string(),
            GIVEN_NOTE => "the task's note".to_string(),
            "episode" => "a memory".to_string(),
            "entity" => "a person, place or thing in your record".to_string(),
            "note" => "a note".to_string(),
            "ask" => "a brief Ask wrote from what it read".to_string(),
            BOARD_WORDS => self
                .what
                .clone()
                .unwrap_or_else(|| "what a board holds".into()),
            AGENT_WORDS => match &self.written_under {
                Some(w) if w.memory == MemoryLevel::Compartments => format!(
                    "{}, cleared for {}",
                    self.what.as_deref().unwrap_or("what an agent wrote"),
                    w.compartments.join(", ")
                ),
                Some(w) if w.memory == MemoryLevel::All => format!(
                    "{}, cleared for all of your record",
                    self.what.as_deref().unwrap_or("what an agent wrote")
                ),
                _ => self
                    .what
                    .clone()
                    .unwrap_or_else(|| "what an agent wrote".into()),
            },
            _ => self
                .what
                .clone()
                .unwrap_or_else(|| "something it read".into()),
        };
        if let Some(source) = &self.source {
            out.push_str(&format!(" from {source}"));
        }
        if let Some(area) = &self.area {
            out.push_str(&format!(
                " ({})",
                if area == "private" {
                    "in the vault"
                } else {
                    area.as_str()
                }
            ));
        }
        out
    }
}

fn clip(s: &str) -> String {
    let one_line = crate::one_line(s);
    one_line.chars().take(160).collect()
}

/// The `updated_at` of a governance row made only to hold a clearance or a
/// charter: earlier than any real policy change, so the empty policy it
/// carries never replaces a peer's override on the agents leg.
const NO_POLICY_STAMP: &str = "1970-01-01T00:00:00Z";

/// Make sure the agent has a governance row to hold a clearance or a
/// charter (an empty override, stamped `NO_POLICY_STAMP`), leaving an
/// existing one as it is.
pub(super) fn governance_row_for(conn: &rusqlite::Connection, agent_id: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO governance (id, policy, updated_at) VALUES (?1, '{}', ?2)",
        rusqlite::params![agent_id, NO_POLICY_STAMP],
    )?;
    Ok(())
}

/// The stamp of a clearance no one chose: the one a new agent starts with
/// (`start_with_no_memory`) and the one an agent hosted at the upgrade
/// keeps (`keep_hosted_agents_clearance`). The oldest there is, so either
/// loses to any clearance the owner sets, on any node (`clearance_lww`).
const DEFAULT_CLEARANCE_STAMP: &str = "1970-01-01T00:00:00Z";

/// A NEW AGENT STARTS WITH NO MEMORY (v77): store `none` as its clearance,
/// under the oldest stamp, in the same transaction that makes the agent.
/// Stored, not left unset, so the row the agents leg and a move carry says
/// so to every node — an older one reads an unset clearance as `all`, and
/// the v77 migration of a node that later hosts the agent keeps an unset
/// one as `all` — while any clearance the owner sets, anywhere, wins over
/// it. Leaves a clearance already held as it is.
pub(super) fn start_with_no_memory(conn: &rusqlite::Connection, agent_id: &str) -> Result<()> {
    governance_row_for(conn, agent_id)?;
    conn.execute(
        "UPDATE governance SET clearance = ?2, clearance_at = ?3
         WHERE id = ?1 AND clearance IS NULL",
        rusqlite::params![
            agent_id,
            serde_json::to_string(&Clearance::nothing())?,
            DEFAULT_CLEARANCE_STAMP
        ],
    )?;
    Ok(())
}

/// Has a build that starts new agents with no memory opened this file
/// already? It holds a clearance under `DEFAULT_CLEARANCE_STAMP`, which
/// only `start_with_no_memory` and `keep_hosted_agents_clearance` write
/// (or a node running them sent, on the agents leg or in a move) — every
/// other clearance set here, the owner's or a legacy area limit adopted, is
/// stamped after the one it replaces (`agent_clearance_set`). An earlier
/// build of this change numbered its migration v76, so a file at v76 that
/// holds one has had it (the v77 migration).
pub(super) fn started_with_no_memory(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(conn
        .prepare(
            "SELECT 1 FROM governance
             WHERE clearance IS NOT NULL AND clearance_at = ?1 LIMIT 1",
        )?
        .exists([DEFAULT_CLEARANCE_STAMP])?)
}

/// The v77 migration: every agent this node HOSTS that has no clearance
/// stored keeps what it reads today, now stored — `all`, or, for one whose
/// key was limited to life areas before clearances existed (`config.
/// areas`), those areas as compartments (what `adopt_legacy_areas` makes
/// of them; areas that can't be read leave it `all`, its key still holding
/// them). Never an agent known here only from the synced directory: a node
/// upgrading after the agent's host can't tell whether it was made since,
/// under the new default — the host's own migration decides, as for "Ask
/// may use" (v75). Stored under the oldest stamp, so it never outranks a
/// clearance the owner set on another node. The number kept.
pub(super) fn keep_hosted_agents_clearance(conn: &rusqlite::Connection) -> Result<usize> {
    let hosted: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT a.id, a.config FROM agents a
             LEFT JOIN governance g ON g.id = a.id
             WHERE a.id != 'global' AND g.clearance IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let mut kept = 0;
    for (id, config) in hosted {
        if !agent_id_shaped(&id) {
            continue;
        }
        let areas: Vec<String> = serde_json::from_str::<Value>(&config)
            .ok()
            .and_then(|c| c.get("areas").cloned())
            .and_then(|a| serde_json::from_value(a).ok())
            .unwrap_or_default();
        let clearance = if areas.is_empty() {
            Clearance::all()
        } else {
            Clearance::check(&json!({"memory": "compartments", "compartments": areas}))
                .unwrap_or_else(|_| Clearance::all())
        };
        governance_row_for(conn, &id)?;
        kept += conn.execute(
            "UPDATE governance SET clearance = ?2, clearance_at = ?3
             WHERE id = ?1 AND clearance IS NULL",
            rusqlite::params![
                id,
                serde_json::to_string(&clearance)?,
                DEFAULT_CLEARANCE_STAMP
            ],
        )?;
    }
    Ok(kept)
}

/// WHICH CLEARANCE a run started under (`agent_tasks.clearance_at`) and
/// which one an agent holds now (`with_own_reports`): the stamp its MEMORY
/// was last changed under and a hash of that memory's VALUE,
/// `<stamp>#<16 hex>` — its level and compartments as this build reads them
/// (`Clearance::read_stored`), in canonical form (`canonical_clearance`).
/// Stamps have whole seconds, and two nodes can store different clearances
/// under one stamp (`clearance_lww` keeps the greater text on a tie), so
/// the stamp alone can't tell them apart; two texts of one value (keys in
/// another order, a list in another order) are one clearance. The talk
/// list and the boards are NOT part of it: they say whom the agent may
/// message and which boards it may use, not what of the record a run could
/// read (what it read from a board travels as a label of its own,
/// `BOARD_WORDS`) — so the owner changing either never makes the agent's
/// running tasks count as started under another clearance. The stamp is
/// the one its memory was last changed under (`MEMORY_AT`, kept in the
/// stored clearance by `agent_clearance_set`; the clearance's own stamp
/// when it holds none). Empty when there is no stamp, or the text doesn't
/// read as a clearance (it names none, so it admits no report).
pub fn clearance_identity(raw: &str, at: &str) -> String {
    if at.is_empty() {
        return String::new();
    }
    match Clearance::read_stored(raw) {
        Some(c) => format!(
            "{}#{}",
            memory_stamp(raw, at),
            &crate::ids::content_hash(canonical_clearance(&c).as_bytes())[..16]
        ),
        None => String::new(),
    }
}

/// The key, in a stored clearance, of the stamp its memory (level and
/// compartments) was last changed under. It travels inside the clearance's
/// text — on the agents leg, in a move, in the journal — so every node
/// names the same identity. An older build ignores it.
const MEMORY_AT: &str = "memory_at";

/// The stamp a stored clearance's memory was last changed under: its
/// `MEMORY_AT`, when that is a whole-second UTC stamp no later than the
/// clearance's own stamp `at` (it is the stamp of a change at or before
/// the last one) — else `at`.
fn memory_stamp(raw: &str, at: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get(MEMORY_AT)?.as_str().map(String::from))
        .filter(|m| super::charters::stamp_shaped(m) && m.as_str() <= at)
        .unwrap_or_else(|| at.to_string())
}

/// A clearance's MEMORY as one text: its level and its compartments sorted,
/// each once, in the fixed form an earlier build hashed for a clearance with
/// no talk list and no boards (so the identities of runs it started still
/// match).
fn canonical_clearance(c: &Clearance) -> String {
    let mut compartments = c.compartments.clone();
    compartments.sort();
    compartments.dedup();
    let canonical = Clearance {
        memory: c.memory,
        compartments,
        ..Default::default()
    };
    serde_json::to_string(&canonical).unwrap_or_default()
}

/// THE CLEARANCE'S OWN LAST-WRITER-WINS: store `raw`, stamped `at`, when
/// it is newer than the clearance held (none held, a later stamp, or —
/// on an equal stamp — the greater stored form, so two nodes that changed
/// it in the same second keep the same one). The policy beside it and its
/// `updated_at` are never read or touched. The row must exist. The number
/// of rows changed.
pub(crate) fn clearance_lww(
    conn: &rusqlite::Connection,
    agent_id: &str,
    raw: &str,
    at: &str,
) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE governance SET clearance = ?2, clearance_at = ?3
         WHERE id = ?1 AND (
             clearance IS NULL OR clearance_at IS NULL OR ?3 > clearance_at
             OR (?3 = clearance_at AND ?2 > clearance))",
        rusqlite::params![agent_id, raw, at],
    )?)
}

/// THE FLOW CHECK. May content with these labels reach this agent by this
/// channel? Ok, or the reason it may not (naming the first label refused,
/// never its content). Every path that hands content to an agent calls it
/// — its reads (the key's compartment filter is the set form; MCP checks
/// each result again), its briefs, and later messages and board entries.
/// It fails closed:
/// - the vault never reaches an agent, at any level, by any channel;
/// - `none` admits only the owner's own words;
/// - the note the owner gave with a task (`GIVEN_NOTE`) passes at every
///   level in a BRIEF alone; anywhere else it is the note it is;
/// - `all` admits anything else not private, but content whose area isn't
///   known only when it was read with the vault locked;
/// - `compartments` admits what its compartments admit, and nothing whose
///   area isn't known;
/// - a BRIEF carries no record content without an id (`unlabeled`: a raw
///   query, graph names, a result cut short in the trace), whatever the
///   clearance: a brief is checked again right before it is handed over,
///   from what the record says then, and such content can't be read
///   again — moved into the vault while the task waited, it would still go;
/// - nor anything read through a virtual-source handle (`READ_IN_PLACE`:
///   archived mail, the `gmail` source, mounts), whatever the clearance —
///   `all` included: it is read in place and its privacy judged only as it
///   is read, so a privacy rule added before dispatch couldn't reach a
///   brief quoting it;
/// - what a board holds (`BOARD_WORDS`) reaches, at any level and by any
///   channel, only a reader cleared for that board (`board_cleared`: its
///   `boards` names it and it is cleared for the board's one compartment);
///   one that names no board reaches no one.
pub fn flow_check(
    labels: &[ContentLabel],
    to: &ResolvedClearance,
    via: Channel,
) -> std::result::Result<(), String> {
    match via {
        Channel::Message { sender } if !sender.clearance.talk.contains(&to.agent_id) => {
            return Err(format!(
                "{} isn't cleared to message {}",
                sender.agent_id, to.agent_id
            ));
        }
        Channel::Board { board } if !to.clearance.boards.iter().any(|b| b == board) => {
            return Err(format!(
                "{} isn't cleared for the board {board}",
                to.agent_id
            ));
        }
        _ => {}
    }
    for label in labels {
        if label.area.as_deref() == Some("private") {
            return Err(format!(
                "{} is in your vault, and the vault never reaches an agent",
                label.describe()
            ));
        }
        if label.kind == OWNER_WORDS || label.kind == PACKAGE_WORDS {
            continue;
        }
        // the owner gave it with the task: in the brief, and nowhere else
        if matches!(via, Channel::Brief) && label.kind == GIVEN_NOTE {
            continue;
        }
        if matches!(via, Channel::Brief) && label.kind == UNLABELED {
            return Err(format!(
                "{} can't be checked again before the task runs",
                label.describe()
            ));
        }
        if matches!(via, Channel::Brief) && label.is_read_in_place() {
            return Err(format!(
                "{} — whether it is private is decided only as it is read, so it can't be \
                 checked again before the task runs",
                label.describe()
            ));
        }
        // what a board holds reaches only a reader cleared for that board —
        // its clearance names it and covers its one compartment, at any
        // level (`board_cleared`, as `board_check`)
        if label.kind == BOARD_WORDS {
            match (&label.board, &label.compartment) {
                (Some(board), Some(compartment)) => {
                    board_cleared(to, board, compartment)
                        .map_err(|why| format!("{} — {why}", label.describe()))?;
                }
                _ => {
                    return Err(format!(
                        "{} names no board it can be checked against",
                        label.describe()
                    ))
                }
            }
            continue;
        }
        match to.clearance.memory {
            MemoryLevel::None => {
                return Err(format!(
                    "this agent is cleared for none of your record, and {} isn't your own words",
                    label.describe()
                ));
            }
            MemoryLevel::All => {
                if label.area.is_none() && !label.locked {
                    return Err(format!(
                        "{} was read with your vault open and can't be told apart from the vault",
                        label.describe()
                    ));
                }
            }
            MemoryLevel::Compartments => {
                // an agent's words carry at most what it was cleared for:
                // taken only from a writer cleared for no more than this
                // reader (no memory, or compartments it holds too)
                let admitted = match label.kind.as_str() {
                    AGENT_WORDS => written_within(label, &to.clearance.compartments),
                    // what the line carries is labelled beside it
                    LOG_WORDS => true,
                    _ => to.filter.as_ref().is_some_and(|f| f.admits(label)),
                };
                if !admitted {
                    return Err(format!(
                        "{} is outside its compartments ({})",
                        label.describe(),
                        if to.clearance.compartments.is_empty() {
                            "none".to_string()
                        } else {
                            to.clearance.compartments.join(", ")
                        }
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Were these agent's words written under a clearance no wider than
/// `compartments` — by an agent cleared for none of the record, or for
/// compartments all of which these name too? Fails closed: an unknown
/// clearance, `all`, or one compartment more is wider.
fn written_within(label: &ContentLabel, compartments: &[String]) -> bool {
    match &label.written_under {
        Some(w) => match w.memory {
            MemoryLevel::None => true,
            MemoryLevel::Compartments => {
                !w.compartments.is_empty()
                    && w.compartments.iter().all(|c| compartments.contains(c))
            }
            MemoryLevel::All => false,
        },
        None => false,
    }
}

/// MAY THIS AGENT SEE THIS BOARD AT ALL (v79)? Its `boards` must name the
/// board, and it must be cleared for the board's ONE compartment: `all`
/// is cleared for every compartment, `compartments` only for those it
/// names (the exact canonical label — `area:work` doesn't reach a board of
/// `project:Launch`), `none` for none. A board in the vault never reaches
/// an agent. What each ENTRY may carry to it is `flow_check` on the
/// entry's labels (`Channel::Board`). Fails closed.
pub fn board_check(
    to: &ResolvedClearance,
    board: &str,
    compartment: &str,
    area: &str,
) -> std::result::Result<(), String> {
    if area == "private" {
        return Err(format!(
            "the board {board} is in your vault, and the vault never reaches an agent"
        ));
    }
    board_cleared(to, board, compartment)
}

/// Is this reader cleared for this board — its `boards` names it and it is
/// cleared for the board's one compartment? (`board_check` without the
/// vault test, which `flow_check` makes on every label.)
fn board_cleared(
    to: &ResolvedClearance,
    board: &str,
    compartment: &str,
) -> std::result::Result<(), String> {
    if !to.clearance.boards.iter().any(|b| b == board) {
        return Err(format!(
            "{} isn't cleared for the board {board}",
            to.agent_id
        ));
    }
    let cleared = match to.clearance.memory {
        MemoryLevel::None => false,
        MemoryLevel::All => Compartment::parse(compartment).is_some(),
        MemoryLevel::Compartments => to.clearance.compartments.iter().any(|c| c == compartment),
    };
    if !cleared {
        return Err(format!(
            "{} isn't cleared for {compartment}, the compartment the board {board} belongs to",
            to.agent_id
        ));
    }
    Ok(())
}

/// `Store::agent_task_clearance_unchanged`, inside another operation.
fn task_clearance_unchanged(
    conn: &rusqlite::Connection,
    task_id: &str,
) -> Result<Option<Clearance>> {
    let Some((agent, under)) = conn
        .query_row(
            "SELECT agent_id, clearance_at FROM agent_tasks WHERE id = ?1",
            [task_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let Some(agent) = agent else {
        return Ok(None);
    };
    let (raw, at): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT clearance, clearance_at FROM governance WHERE id = ?1",
            [&agent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or((None, None));
    let now = match (&raw, &at) {
        (Some(raw), Some(at)) => Some(clearance_identity(raw, at)),
        _ => None,
    }
    .filter(|identity| !identity.is_empty());
    if now != under.filter(|u| !u.is_empty()) {
        return Ok(None);
    }
    Ok(Some(match raw {
        Some(raw) => Clearance::from_stored(&raw),
        None => Clearance::nothing(),
    }))
}

/// THE CLEARANCE AN AGENT'S WORDS COUNT AS WRITTEN UNDER: the one it holds.
/// An agent of no memory that the owner let see notes, tasks or jobs writes
/// under the life areas those keep to (`areas_but_health`): only a reader
/// cleared for them all takes its words. So does one they were turned off
/// for since — what it read before isn't recorded.
fn words_under(conn: &rusqlite::Connection, agent_id: &str) -> Result<Clearance> {
    let (raw, sees): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT clearance, sees FROM governance WHERE id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let mut clearance = raw.map_or_else(Clearance::nothing, |raw| Clearance::from_stored(&raw));
    let sees = sees
        .map(|raw| super::Sees::from_stored(&raw))
        .unwrap_or_default();
    if clearance.memory == MemoryLevel::None
        && ["notes", "tasks", "agents", "origin"]
            .iter()
            .any(|kind| sees.decided(kind))
    {
        clearance.memory = MemoryLevel::Compartments;
        clearance.compartments = super::areas_but_health();
    }
    Ok(clearance)
}

/// A RUN'S OWN WORDS, under the clearance it STARTED under: known only while
/// its agent still holds that one (or the run never began).
pub(super) fn run_words(conn: &rusqlite::Connection, task_id: &str) -> Result<ContentLabel> {
    let (agent, began): (Option<String>, Option<String>) = conn.query_row(
        "SELECT agent_id, started_at FROM agent_tasks WHERE id = ?1",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let agent = agent.unwrap_or_default();
    let name = super::agent_log::name_in(conn, &agent)?;
    let label = ContentLabel::agent_wrote(&agent, &name, &words_under(conn, &agent)?);
    if began.is_some() && task_clearance_unchanged(conn, task_id)?.is_none() {
        return Ok(label.under_another_clearance(&name));
    }
    Ok(label)
}

impl Store {
    /// An agent's clearance: the stored one, or the default when none is
    /// set — `none` (v77): a new agent starts with no memory, and an agent
    /// known here only from the directory whose host hasn't said otherwise
    /// reads as none here (fail closed; the host's own clearance arrives on
    /// the agents leg).
    pub fn agent_clearance(&self, agent_id: &str) -> Result<Clearance> {
        let conn = self.lock();
        let raw: Option<Option<String>> = conn
            .query_row(
                "SELECT clearance FROM governance WHERE id = ?1",
                [agent_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match raw.flatten() {
            Some(raw) => Clearance::from_stored(&raw),
            None => Clearance::nothing(),
        })
    }

    /// THE CLEARANCE A TASK'S RUN STARTED UNDER, while its agent still holds
    /// it: the run recorded which one as it started (`agent_tasks.
    /// clearance_at`, `clearance_identity` — none when none was stored), and
    /// that is the one held now. None when it changed since (narrowed,
    /// widened, replaced under the same stamp) or can't be told — what the
    /// run read was cleared under a clearance whose value is no longer
    /// known here. Where a run's report is filed rests on it.
    pub fn agent_task_clearance_unchanged(&self, task_id: &str) -> Result<Option<Clearance>> {
        task_clearance_unchanged(&self.lock(), task_id)
    }

    /// What a run's words carry of their writer (`run_words`).
    pub fn agent_run_words_label(&self, task_id: &str) -> Result<ContentLabel> {
        run_words(&self.lock(), task_id)
    }

    /// The clearance an agent's words count as written under (`words_under`).
    pub fn agent_words_under(&self, agent_id: &str) -> Result<Clearance> {
        words_under(&self.lock(), agent_id)
    }

    /// Is this agent's stored clearance one that this build can read and
    /// that clears it for none of the record — no memory, and no other kind
    /// of data turned on (`sees.rs`)? False for no clearance stored
    /// and for one that can't be read — reads refuse both anyway
    /// (`agent_clearance` reads them as none), but nothing that can't be
    /// undone, like taking its key away, rests on what isn't stored.
    pub fn agent_cleared_for_none(&self, agent_id: &str) -> Result<bool> {
        let conn = self.lock();
        let (raw, sees): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT clearance, sees FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        let none = raw
            .and_then(|raw| Clearance::read_stored(&raw))
            .is_some_and(|c| c.memory == MemoryLevel::None);
        Ok(none && !sees.is_some_and(|raw| super::Sees::from_stored(&raw).any()))
    }

    /// Whether a clearance was ever stored for this agent (false = it
    /// reads as the default, none).
    pub fn agent_clearance_is_set(&self, agent_id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT clearance IS NOT NULL FROM governance WHERE id = ?1",
                [agent_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// An agent's clearance exactly as stored, with its own stamp
    /// (`clearance_at`) — what a move carries, so the receiver keeps the
    /// same row the agents leg would bring; None when none is set.
    pub fn agent_clearance_stored(&self, agent_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT clearance, clearance_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(raw), at)) => Some((raw, at.unwrap_or_default())),
            _ => None,
        })
    }

    /// Save an agent's clearance beside its policy override: the same
    /// row, the same journal and the same sync leg as the policy, under a
    /// stamp of its own (`clearance_at`, later than the one it replaces) —
    /// the policy's `updated_at` is left as it is, so neither change can
    /// undo the other on a peer. The agent must be known here (configured
    /// on this node, or listed in the synced directory). Only the owner
    /// with the vault open may call this — the HTTP layer checks; the store
    /// records who.
    pub fn agent_clearance_set(
        &self,
        actor: &Actor,
        agent_id: &str,
        clearance: &Clearance,
    ) -> Result<Clearance> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a clearance belongs to one agent"));
        }
        let known = self.agent(agent_id)?.is_some()
            || self
                .agent_directory()?
                .iter()
                .any(|(a, _, _)| a.id == agent_id);
        if !known {
            return Err(anyhow!("no such agent"));
        }
        let mut stored = clearance.clone();
        stored.talk.retain(|a| a != agent_id);
        let conn = self.lock();
        let (previous, previous_at): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT clearance, clearance_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((None, None));
        let at = super::repair::stamp_after(previous_at.as_deref().unwrap_or(""));
        // the stamp its memory was last changed under: kept while only the
        // talk list or the boards change, so its running tasks still count
        // as started under the clearance it holds (`clearance_identity`)
        let memory_at = match (&previous, &previous_at) {
            (Some(raw), Some(was))
                if Clearance::read_stored(raw)
                    .is_some_and(|c| canonical_clearance(&c) == canonical_clearance(&stored)) =>
            {
                memory_stamp(raw, was)
            }
            _ => at.clone(),
        };
        let mut text = serde_json::to_value(&stored)?;
        text[MEMORY_AT] = json!(memory_at);
        governance_row_for(&conn, agent_id)?;
        conn.execute(
            "UPDATE governance SET clearance = ?2, clearance_at = ?3 WHERE id = ?1",
            rusqlite::params![agent_id, text.to_string(), at],
        )?;
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "clearance_set",
            &format!("clearance_set:{agent_id}:{at}"),
            &json!({"id": agent_id, "clearance": stored}),
        )?;
        Ok(stored)
    }

    /// Take a clearance as stored on another node (`raw`, stamped `at` — a
    /// moved agent's bundle) by the same rule as the agents leg: only when
    /// it is newer than the one held here (`clearance_lww`). The stamp is
    /// kept as it came, so a change made after it, anywhere, still wins;
    /// the text is read as any stored clearance is (`from_stored`, failing
    /// closed). Whether it was taken.
    pub fn agent_clearance_adopt(
        &self,
        actor: &Actor,
        agent_id: &str,
        raw: &str,
        at: &str,
    ) -> Result<bool> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a clearance belongs to one agent"));
        }
        let conn = self.lock();
        governance_row_for(&conn, agent_id)?;
        if clearance_lww(&conn, agent_id, raw, at)? == 0 {
            return Ok(false);
        }
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "clearance_adopted",
            &format!("clearance_adopted:{agent_id}:{at}"),
            &json!({"id": agent_id, "clearance": Clearance::from_stored(raw)}),
        )?;
        Ok(true)
    }

    /// Did every task of this agent running now start under the clearance
    /// it holds now (`agent_tasks.clearance_at` is the identity of the one
    /// held, `clearance_identity`)? False when one started under another —
    /// the owner changed the clearance while it ran, and what it read then
    /// can be more than the clearance now admits — or recorded none, or the
    /// agent holds no clearance with a stamp. True when none is running.
    pub fn agent_runs_under_its_clearance(&self, agent_id: &str) -> Result<bool> {
        let now = self
            .agent_clearance_stored(agent_id)?
            .map(|(raw, at)| clearance_identity(&raw, &at))
            .unwrap_or_default();
        let conn = self.lock();
        let running: bool = conn
            .prepare(
                "SELECT 1 FROM agent_tasks WHERE agent_id = ?1 AND status = 'running' LIMIT 1",
            )?
            .exists([agent_id])?;
        if !running {
            return Ok(true);
        }
        if now.is_empty() {
            return Ok(false);
        }
        let other: bool = conn
            .prepare(
                "SELECT 1 FROM agent_tasks WHERE agent_id = ?1 AND status = 'running'
                   AND (clearance_at IS NULL OR clearance_at != ?2) LIMIT 1",
            )?
            .exists([agent_id, &now])?;
        Ok(!other)
    }

    /// An agent's clearance with its compartments resolved here.
    pub fn resolve_clearance(&self, agent_id: &str) -> Result<ResolvedClearance> {
        let clearance = self.agent_clearance(agent_id)?;
        // its compartments hold its own reports too (`with_own_reports`) —
        // of runs started under this clearance, its stamp and its value
        // (`clearance_identity`; no stamp: none)
        let filter = match clearance.memory {
            MemoryLevel::Compartments => {
                let since = self
                    .agent_clearance_stored(agent_id)?
                    .map(|(raw, at)| clearance_identity(&raw, &at))
                    .unwrap_or_default();
                Some(
                    self.compartment_filter(&clearance.compartments)?
                        .with_own_reports(agent_id, &since),
                )
            }
            _ => None,
        };
        Ok(ResolvedClearance {
            agent_id: agent_id.to_string(),
            clearance,
            filter,
        })
    }

    /// Labels of these episodes, from what the record holds: area, source,
    /// linked Projects, the recorded writer, and whether its words aren't
    /// the owner's (`not_owners_words_sql`, then the owner's list). A
    /// provenance read over ids the caller was already shown, so it
    /// ignores the vault and compartment filters (it returns no content).
    /// An id the record doesn't hold labels nothing and is left out; every
    /// other one is labelled, however many (read in chunks of 500).
    pub fn episode_labels(&self, ids: &[String]) -> Result<Vec<ContentLabel>> {
        let ids: Vec<&String> = ids
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut out = Vec::new();
        for chunk in ids.chunks(500) {
            out.extend(self.episode_labels_chunk(chunk)?);
        }
        Ok(out)
    }

    fn episode_labels_chunk(&self, ids: &[&String]) -> Result<Vec<ContentLabel>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; ids.len()].join(",");
        let conn = self.lock();
        let owned = super::owned::OwnedWords::load(&conn)?;
        let mut labels: Vec<ContentLabel> = {
            let mut stmt = conn.prepare(&format!(
                "SELECT e.id, e.scope, {}, CASE WHEN {} THEN 1 ELSE 0 END
                 FROM episodes e /* all-episodes: labels of memories a reader was already shown */
                 {} WHERE e.id IN ({marks})",
                super::owned::candidate_cols(),
                super::provenance::not_owners_words_sql("e."),
                super::owned::candidate_joins(),
            ))?;
            let mut rows = stmt.query(rusqlite::params_from_iter(ids.iter()))?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let candidate = super::owned::Candidate::from_row(row, 2)?;
                let not_owners: i64 = row.get(8)?;
                let outside = not_owners != 0 && !owned.covers(&candidate)?;
                out.push(ContentLabel {
                    kind: "episode".into(),
                    id: Some(row.get(0)?),
                    area: Some(row.get(1)?),
                    source: Some(candidate.source.clone()),
                    projects: Vec::new(),
                    writer: candidate.writer.clone(),
                    outside,
                    locked: false,
                    what: None,
                    // filled below, from the recorded origin
                    report_of: None,
                    report_clearance_at: None,
                    written_under: None,
                    board: None,
                    compartment: None,
                });
            }
            out
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT ee.episode_id, en.id FROM episode_entities ee /* all-episodes: links of memories a reader was already shown */
             JOIN entities en ON en.id = ee.entity_id
             WHERE ee.episode_id IN ({marks}) AND en.type = 'Project'"
        ))?;
        let links = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for link in links {
            let (episode, project) = link?;
            if let Some(label) = labels
                .iter_mut()
                .find(|l| l.id.as_deref() == Some(episode.as_str()))
            {
                if !label.projects.contains(&project) {
                    label.projects.push(project);
                }
            }
        }
        for label in &mut labels {
            label.projects.sort();
        }
        // whose report each one is: an `agent` memory whose recorded origin
        // names a task of that agent
        let mut stmt = conn.prepare(&format!(
            "SELECT o.episode_id, t.agent_id, t.clearance_at FROM episode_origin o
             JOIN agent_tasks t ON t.id = o.task
             JOIN episodes e ON e.id = o.episode_id /* all-episodes: provenance of memories a reader was already shown */
             WHERE o.episode_id IN ({marks}) AND e.source = 'agent' AND t.agent_id IS NOT NULL"
        ))?;
        let reports = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for report in reports {
            let (episode, agent, under) = report?;
            if let Some(label) = labels
                .iter_mut()
                .find(|l| l.id.as_deref() == Some(episode.as_str()))
            {
                label.report_of = Some(agent);
                label.report_clearance_at = under;
            }
        }
        Ok(labels)
    }

    /// These labels read again from the record: each memory's, note's and
    /// board's as the record has it NOW (moved into the vault, given another
    /// area, linked to another Project, a board's compartment), each
    /// entity's life area as it is now (the rest of its label as it was), a
    /// message's (`LOG_WORDS`) put away or not, the rest as they were. One
    /// the record no longer holds keeps its old label; a message no longer
    /// held is private, and so is a task's note (`GIVEN_NOTE`).
    pub fn labels_read_again(&self, labels: &[ContentLabel]) -> Result<Vec<ContentLabel>> {
        let mut fresh = self.record_labels_read_again(labels)?;
        self.log_labels_read_again(&mut fresh)?;
        Ok(fresh)
    }

    /// `labels_read_again`, but for the messages (`agent_log.rs` reads those).
    pub(super) fn record_labels_read_again(
        &self,
        labels: &[ContentLabel],
    ) -> Result<Vec<ContentLabel>> {
        let ids_of = |kinds: &[&str]| -> Vec<String> {
            labels
                .iter()
                .filter(|l| kinds.contains(&l.kind.as_str()))
                .filter_map(|l| l.id.clone())
                .collect()
        };
        let episodes = self.episode_labels(&ids_of(&["episode"]))?;
        let notes = self.note_labels(&ids_of(&["note", BOARD_WORDS, GIVEN_NOTE]))?;
        let entities = self.entity_labels(&ids_of(&["entity"]))?;
        Ok(labels
            .iter()
            .map(|label| {
                let fresh = match label.kind.as_str() {
                    "episode" => &episodes,
                    "note" | BOARD_WORDS => &notes,
                    "entity" => {
                        let mut label = label.clone();
                        if let Some(now) = entities.iter().find(|f| f.id == label.id) {
                            label.area = now.area.clone();
                        }
                        return label;
                    }
                    // one deleted, or not here to ask about, goes no further
                    GIVEN_NOTE => {
                        let id = label.id.as_deref().unwrap_or_default();
                        let here = self.given_note_stands(id).ok() == Some(GivenStands::Here);
                        let now = notes.iter().find(|f| here && f.id == label.id);
                        let mut label = label.clone();
                        label.area = now.map_or(Some("private".into()), |n| n.area.clone());
                        return label;
                    }
                    _ => return label.clone(),
                };
                fresh
                    .iter()
                    .find(|f| f.id == label.id)
                    .cloned()
                    .unwrap_or_else(|| label.clone())
            })
            .collect())
    }

    /// Labels of these entities (graph content a read returns beside its
    /// memories — a dossier, an edge's far end): kind `entity` and the
    /// entity's own life area, nothing else, so a compartment filter admits
    /// one by its areas alone, as `scope_guard` does. Like `episode_labels`,
    /// a provenance read that ignores the filters; an unknown id labels
    /// nothing, and every other one is labelled, however many (read in
    /// chunks of 500 — never the first N).
    pub fn entity_labels(&self, ids: &[String]) -> Result<Vec<ContentLabel>> {
        let ids: Vec<&String> = ids
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut out = Vec::new();
        for chunk in ids.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            let conn = self.lock();
            let mut stmt = conn.prepare(&format!(
                "SELECT id, scope FROM entities WHERE id IN ({marks})"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                Ok(ContentLabel {
                    kind: "entity".into(),
                    id: Some(r.get(0)?),
                    area: Some(r.get(1)?),
                    ..Default::default()
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Labels of these live notes: area, writer (owner / agent /
    /// imported, from the note's origin) and whether that's outside text.
    /// Like `episode_labels`, a provenance read that ignores the filters,
    /// labelling every id it holds (in chunks of 500).
    pub fn note_labels(&self, ids: &[String]) -> Result<Vec<ContentLabel>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(500) {
            out.extend(self.note_labels_chunk(chunk)?);
        }
        Ok(out)
    }

    fn note_labels_chunk(&self, ids: &[String]) -> Result<Vec<ContentLabel>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; ids.len()].join(",");
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT id, scope, origin, kind, board, compartment FROM notes_index
             WHERE id IN ({marks})"
        ))?;
        type Row = (
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
        );
        let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, scope, origin, kind, board, compartment): Row = row?;
            // a board (v79): what it holds reaches only a reader cleared
            // for it, whatever its area (`BOARD_WORDS`); one that names no
            // board or compartment reaches no one
            if kind == super::coordination::BOARD_KIND {
                let mut label = ContentLabel::board_read(
                    &id,
                    board.as_deref().unwrap_or_default(),
                    compartment.as_deref().unwrap_or_default(),
                    &scope,
                );
                label.board = board.filter(|b| !b.is_empty());
                label.compartment = compartment.filter(|c| !c.is_empty());
                out.push(label);
                continue;
            }
            out.push(ContentLabel::note(&id, &scope, NoteWriter::of(&origin)));
        }
        Ok(out)
    }

    /// Record the labels of the outside text that tainted an ask (beside
    /// its reason string, `ask_set_tainted`).
    pub fn ask_set_taint_labels(&self, id: &str, labels: &[ContentLabel]) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE ask_log SET taint_labels = ?2 WHERE id = ?1",
            rusqlite::params![id, serde_json::to_string(labels)?],
        )?;
        Ok(())
    }

    /// The taint labels recorded on these asks, all of them, in order.
    /// Reads past the vault guard (as `ask_turns_tainted`): a sealed
    /// turn's taint still counts.
    pub fn ask_taint_labels(&self, ids: &[String]) -> Result<Vec<ContentLabel>> {
        let conn = self.lock();
        let mut out = Vec::new();
        for id in ids {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT taint_labels FROM ask_log WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if let Some(raw) = raw {
                out.extend(serde_json::from_str::<Vec<ContentLabel>>(&raw).unwrap_or_default());
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::{EntityRef, EpisodeDraft, IngestBatch};
    use crate::time::{now_utc, EventTime, TimeUncertainty};

    fn resolved(clearance: Clearance, filter: Option<CompartmentFilter>) -> ResolvedClearance {
        ResolvedClearance {
            agent_id: "ag_x".into(),
            clearance,
            filter,
        }
    }

    fn episode(area: &str, source: &str) -> ContentLabel {
        ContentLabel {
            kind: "episode".into(),
            area: Some(area.into()),
            source: Some(source.into()),
            ..Default::default()
        }
    }

    #[test]
    fn test_flow_check_levels() {
        let words = ContentLabel::owner_words("email the plumber");
        let work = episode("work", "git");
        let vaulted = episode("private", "notes");
        let unknown_open = ContentLabel::unlabeled("a raw query", false);
        let unknown_locked = ContentLabel::unlabeled("a raw query", true);

        // none: only the owner's own words
        let none = resolved(Clearance::nothing(), None);
        assert!(flow_check(std::slice::from_ref(&words), &none, Channel::Brief).is_ok());
        assert!(flow_check(&[words.clone(), work.clone()], &none, Channel::Brief).is_err());
        assert!(flow_check(std::slice::from_ref(&work), &none, Channel::Read).is_err());

        // all: everything but the vault; unknown areas only when read locked
        let all = resolved(Clearance::all(), None);
        assert!(flow_check(
            &[work.clone(), ContentLabel::ask_wrote(true)],
            &all,
            Channel::Brief
        )
        .is_ok());
        assert!(flow_check(&[work.clone(), unknown_locked.clone()], &all, Channel::Read).is_ok());
        let refused = flow_check(std::slice::from_ref(&vaulted), &all, Channel::Read).unwrap_err();
        assert!(refused.contains("vault"), "{refused}");
        assert!(flow_check(std::slice::from_ref(&unknown_open), &all, Channel::Brief).is_err());
        assert!(flow_check(&[ContentLabel::ask_wrote(false)], &all, Channel::Brief).is_err());
        // a brief carries no record content it can't check again at
        // dispatch, read locked or not
        let refused = flow_check(
            &[work.clone(), unknown_locked.clone()],
            &all,
            Channel::Brief,
        )
        .unwrap_err();
        assert!(refused.contains("checked again"), "{refused}");

        // compartments: what they admit, nothing unknown
        let c = Clearance {
            memory: MemoryLevel::Compartments,
            compartments: vec!["area:work".into()],
            ..Default::default()
        };
        let comp = resolved(c, Some(CompartmentFilter::areas_only(&["work".into()])));
        assert!(flow_check(&[words.clone(), work.clone()], &comp, Channel::Brief).is_ok());
        assert!(flow_check(&[episode("health", "x")], &comp, Channel::Read).is_err());
        assert!(flow_check(std::slice::from_ref(&unknown_locked), &comp, Channel::Brief).is_err());
        assert!(flow_check(&[ContentLabel::ask_wrote(true)], &comp, Channel::Brief).is_err());
        // the vault, whatever the label's other compartments say
        assert!(flow_check(&[episode("private", "git")], &comp, Channel::Read).is_err());
    }

    /// What was read through a virtual-source handle never goes in a
    /// brief, at any clearance — `all` with the vault locked included —
    /// and nor does what an earlier build labelled the same reads; other
    /// outside text is left to the clearance.
    #[test]
    fn test_no_brief_carries_what_was_read_in_place() {
        let mail = ContentLabel::read_in_place("gmail", true);
        let legacy = ContentLabel::outside("a mounted source (gmail)", true);
        let web = ContentLabel::outside("a web page (https://example.com/a)", true);
        assert!(mail.is_read_in_place() && mail.outside && legacy.is_read_in_place());
        assert!(!web.is_read_in_place());
        let comp = resolved(
            Clearance {
                memory: MemoryLevel::Compartments,
                compartments: vec!["area:work".into()],
                ..Default::default()
            },
            Some(CompartmentFilter::areas_only(&["work".into()])),
        );
        for to in [
            resolved(Clearance::all(), None),
            comp,
            resolved(Clearance::nothing(), None),
        ] {
            for label in [&mail, &legacy] {
                let refused = flow_check(
                    &[ContentLabel::owner_words("pay it"), label.clone()],
                    &to,
                    Channel::Brief,
                )
                .unwrap_err();
                assert!(
                    to.clearance.memory == MemoryLevel::None
                        || refused.contains("decided only as it is read"),
                    "{refused}"
                );
            }
        }
        let all = resolved(Clearance::all(), None);
        assert!(flow_check(std::slice::from_ref(&web), &all, Channel::Brief).is_ok());
    }

    #[test]
    fn test_flow_check_messages_and_boards() {
        // the extension points a later phase builds on
        let talker = Clearance {
            talk: vec!["ag_x".into()],
            ..Default::default()
        };
        let sender = ResolvedClearance {
            agent_id: "ag_sender".into(),
            clearance: talker,
            filter: None,
        };
        let silent = ResolvedClearance {
            agent_id: "ag_other".into(),
            clearance: Clearance::all(),
            filter: None,
        };
        let to = resolved(Clearance::all(), None);
        let words = [ContentLabel::owner_words("hi")];
        assert!(flow_check(&words, &to, Channel::Message { sender: &sender }).is_ok());
        assert!(flow_check(&words, &to, Channel::Message { sender: &silent }).is_err());
        // a message still carries only what the recipient may read
        let to_none = resolved(Clearance::nothing(), None);
        let mut sender_to_none = sender.clone();
        sender_to_none.clearance.talk = vec![to_none.agent_id.clone()];
        assert!(flow_check(
            &[episode("work", "git")],
            &to_none,
            Channel::Message {
                sender: &sender_to_none
            }
        )
        .is_err());
        // boards: only those named
        let on_board = Clearance {
            boards: vec!["launch".into()],
            ..Default::default()
        };
        let member = resolved(on_board, None);
        assert!(flow_check(&words, &member, Channel::Board { board: "launch" }).is_ok());
        assert!(flow_check(&words, &member, Channel::Board { board: "other" }).is_err());
        assert!(flow_check(&words, &to, Channel::Board { board: "launch" }).is_err());
        assert!(flow_check(
            &[episode("private", "x")],
            &member,
            Channel::Board { board: "launch" }
        )
        .is_err());
    }

    /// v79: an agent's words reach a compartment-limited agent only from a
    /// writer cleared for no more than it (and `all` takes any of them, as
    /// written with the vault shut); a talk list may name the owner; a
    /// board shows only to an agent whose `boards` names it and that is
    /// cleared for the board's one compartment.
    #[test]
    fn test_agents_words_carry_the_clearance_they_were_written_under() {
        let comp = |labels: &[&str]| {
            let c = Clearance {
                memory: MemoryLevel::Compartments,
                compartments: labels.iter().map(|l| l.to_string()).collect(),
                boards: vec!["launch".into()],
                ..Default::default()
            };
            let areas: Vec<String> = labels
                .iter()
                .filter_map(|l| l.strip_prefix("area:").map(String::from))
                .collect();
            resolved(c, Some(CompartmentFilter::areas_only(&areas)))
        };
        let work = comp(&["area:work"]);
        let work_health = comp(&["area:health", "area:work"]);
        let by_work = ContentLabel::agent_wrote("ag_a", "a", &work.clearance);
        let by_both = ContentLabel::agent_wrote("ag_b", "b", &work_health.clearance);
        let by_all = ContentLabel::agent_wrote("ag_c", "c", &Clearance::all());
        let unknown = ContentLabel {
            kind: AGENT_WORDS.into(),
            outside: true,
            locked: true,
            ..Default::default()
        };
        assert!(flow_check(std::slice::from_ref(&by_work), &work, Channel::Read).is_ok());
        assert!(flow_check(std::slice::from_ref(&by_work), &work_health, Channel::Read).is_ok());
        assert!(flow_check(std::slice::from_ref(&by_both), &work, Channel::Read).is_err());
        assert!(flow_check(std::slice::from_ref(&by_all), &work, Channel::Read).is_err());
        assert!(flow_check(std::slice::from_ref(&unknown), &work, Channel::Read).is_err());
        let all = resolved(Clearance::all(), None);
        for label in [&by_work, &by_both, &by_all, &unknown] {
            assert!(flow_check(std::slice::from_ref(label), &all, Channel::Read).is_ok());
        }
        let none = resolved(Clearance::nothing(), None);
        assert!(flow_check(std::slice::from_ref(&by_work), &none, Channel::Read).is_err());
        // the owner on a talk list
        let c = Clearance::check(&json!({"memory": "all", "talk": ["owner", "ag_x"]})).unwrap();
        assert_eq!(c.talk, vec!["ag_x", "owner"]);
        assert_eq!(
            Clearance::from_stored(r#"{"memory":"all","talk":["owner","nobody"]}"#).talk,
            vec!["owner"]
        );
        // boards: named, and cleared for the board's compartment
        assert!(board_check(&work, "launch", "area:work", "work").is_ok());
        assert!(board_check(&work, "launch", "project:Launch", "work").is_err());
        assert!(board_check(&work, "other", "area:work", "work").is_err());
        assert!(board_check(&work, "launch", "area:work", "private").is_err());
        let mut all_on_board = all.clone();
        all_on_board.clearance.boards = vec!["launch".into()];
        assert!(board_check(&all_on_board, "launch", "project:Launch", "work").is_ok());
        assert!(board_check(&all, "launch", "project:Launch", "work").is_err());
    }

    #[test]
    fn test_clearance_input_and_storage_fail_closed() {
        assert_eq!(
            Clearance::check(
                &json!({"memory": "compartments", "compartments": ["work", "source:substack"]})
            )
            .unwrap()
            .compartments,
            vec!["area:work", "source:substack"]
        );
        for bad in [
            json!({}),
            json!({"memory": "everything"}),
            json!({"memory": "compartments", "compartments": []}),
            json!({"memory": "compartments", "compartments": ["private"]}),
            json!({"memory": "all", "compartments": ["work"]}),
            json!({"memory": "all", "talk": ["not-an-agent"]}),
            json!({"memory": "all", "boards": ["Bad Board"]}),
        ] {
            assert!(Clearance::check(&bad).is_err(), "{bad}");
        }
        // stored: a row that can't be read is nothing; junk entries drop
        assert_eq!(Clearance::from_stored("{not json"), Clearance::nothing());
        assert_eq!(
            Clearance::from_stored(r#"{"memory": "everything"}"#),
            Clearance::nothing()
        );
        let narrowed = Clearance::from_stored(
            r#"{"memory": "compartments", "compartments": ["bogus", "x' OR 1"], "talk": ["x"], "boards": ["ok"]}"#,
        );
        assert_eq!(narrowed.memory, MemoryLevel::Compartments);
        assert!(narrowed.compartments.is_empty() && narrowed.talk.is_empty());
        assert_eq!(narrowed.boards, vec!["ok"]);
        let store = Store::open_in_memory().unwrap();
        let none_left = ResolvedClearance {
            agent_id: "ag_x".into(),
            filter: Some(store.compartment_filter(&narrowed.compartments).unwrap()),
            clearance: narrowed,
        };
        assert!(matches!(none_left.read_access(), ReadAccess::Within(f) if f.admits_nothing()));
    }

    fn draft(
        source_ref: &str,
        source: &str,
        scope: &str,
        entities: Vec<EntityRef>,
    ) -> EpisodeDraft {
        EpisodeDraft {
            source: source.into(),
            source_ref: source_ref.into(),
            kind: "note".into(),
            title: format!("about {source_ref}"),
            body: format!("plain words about {source_ref}"),
            event_time: EventTime::parse_rfc3339("2026-03-01T10:00:00Z", TimeUncertainty::Exact)
                .unwrap(),
            trust: "self".into(),
            scope: Some(scope.into()),
            entities,
            edges: vec![],
        }
    }

    #[test]
    fn test_labels_come_from_the_record() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = EntityRef {
            entity_type: "Project".into(),
            name: "Launch".into(),
            role: "about".into(),
            attributes: vec![],
        };
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![draft("own-1", "memory", "work", vec![project])],
                },
            )
            .unwrap();
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "adapter:imessage".into(),
                    session_id: None,
                    episodes: vec![draft("chat-1", "imessage", "family", vec![])],
                },
            )
            .unwrap();
        let own = crate::ids::episode_id("memory", "own-1");
        let chat = crate::ids::episode_id("imessage", "chat-1");
        let labels = store
            .episode_labels(&[own.clone(), chat.clone(), "ep_0000000000000000".into()])
            .unwrap();
        assert_eq!(
            labels.len(),
            2,
            "an id the record doesn't hold labels nothing"
        );
        // every id it holds is labelled, however many others come first
        let mut crowded: Vec<String> = (0..600).map(|i| format!("ep_{i:016x}")).collect();
        crowded.extend([own.clone(), chat.clone()]);
        assert_eq!(store.episode_labels(&crowded).unwrap().len(), 2);
        // entities too: 600 unknown ids that sort before the real one
        let launch = store.entity_by_name("Launch").unwrap().unwrap().id;
        let mut crowded: Vec<String> = (0..600).map(|i| format!("en_-{i:04}")).collect();
        crowded.push(launch.clone());
        let entities = store.entity_labels(&crowded).unwrap();
        assert_eq!(entities.len(), 1, "the real one, past the first 500");
        assert_eq!(entities[0].id.as_deref(), Some(launch.as_str()));
        let of = |id: &str| labels.iter().find(|l| l.id.as_deref() == Some(id)).unwrap();
        assert_eq!(of(&own).area.as_deref(), Some("work"));
        assert_eq!(of(&own).writer.as_deref(), Some("human:dashboard"));
        assert!(!of(&own).outside);
        assert_eq!(of(&own).projects.len(), 1, "linked to its Project");
        assert_eq!(of(&chat).source.as_deref(), Some("imessage"));
        assert_eq!(of(&chat).writer.as_deref(), Some("adapter:imessage"));
        assert!(of(&chat).outside, "others' words");
        // the Project compartment (by the Project's name) admits the
        // linked memory, in Rust and SQL
        let filter = store
            .compartment_filter(&["project:Launch".to_string()])
            .unwrap();
        assert!(filter.admits(of(&own)) && !filter.admits(of(&chat)));
        let _in = crate::store::enter_compartments(filter);
        assert!(store.episode(&own).unwrap().is_some());
        assert!(store.episode(&chat).unwrap().is_none());
    }

    /// An entity's label read again takes its life area as it is now — one
    /// moved into the vault reads private — and keeps the rest of the label
    /// as it was carried.
    #[test]
    fn test_an_entity_label_read_again_takes_its_area_now() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open_in_memory().unwrap();
        let person = EntityRef {
            entity_type: "Person".into(),
            name: "Ada Quill".into(),
            role: "about".into(),
            attributes: vec![],
        };
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![draft("own-1", "memory", "work", vec![person])],
                },
            )
            .unwrap();
        let ada = store.entity_by_name("Ada Quill").unwrap().unwrap().id;
        store
            .set_entity_scope(&Actor::new("human:dashboard"), "Ada Quill", "work", false)
            .unwrap();
        let mut carried = store.entity_labels(std::slice::from_ref(&ada)).unwrap();
        carried[0].outside = true;
        assert_eq!(carried[0].area.as_deref(), Some("work"));
        store
            .set_entity_scope(
                &Actor::new("human:dashboard"),
                "Ada Quill",
                "private",
                false,
            )
            .unwrap();
        let again = store.labels_read_again(&carried).unwrap();
        assert_eq!(again[0].area.as_deref(), Some("private"));
        assert!(again[0].outside, "the rest as it was carried");
        // one the record doesn't hold keeps its old label
        let gone = ContentLabel {
            kind: "entity".into(),
            id: Some("en_gone".into()),
            area: Some("work".into()),
            ..Default::default()
        };
        assert_eq!(
            store.labels_read_again(&[gone]).unwrap()[0].area.as_deref(),
            Some("work")
        );
    }

    /// Compartments by area, by source and by Project, on the read
    /// surfaces an agent's key reaches, carried to another thread by the
    /// captured read scope — and the SQL agreeing with `admits`.
    #[test]
    fn test_compartments_filter_by_area_source_and_project_across_threads() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = std::sync::Arc::new(Store::open_in_memory().unwrap());
        let project = EntityRef {
            entity_type: "Project".into(),
            name: "Launch".into(),
            role: "about".into(),
            attributes: vec![],
        };
        let mut post = draft("post-1", "substack", "personal", vec![]);
        post.title = "lantern essay".into();
        post.body = "an essay about lanterns".into();
        let mut plan = draft("plan-1", "memory", "family", vec![project]);
        plan.title = "lantern plan".into();
        plan.body = "the launch plan for lanterns".into();
        let mut work = draft("work-1", "memory", "work", vec![]);
        work.title = "lantern review".into();
        work.body = "a review of lanterns at work".into();
        let mut health = draft("health-1", "memory", "health", vec![]);
        health.title = "lantern clinic".into();
        health.body = "lanterns at the clinic".into();
        let mut vaulted = draft("secret-1", "substack", "private", vec![]);
        vaulted.title = "lantern secret".into();
        vaulted.body = "a private lantern draft".into();
        store
            .apply_batch(
                &home,
                &IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![post, plan, work, health, vaulted],
                },
            )
            .unwrap();
        let id = |source: &str, r: &str| crate::ids::episode_id(source, r);
        let all_ids = [
            id("substack", "post-1"),
            id("memory", "plan-1"),
            id("memory", "work-1"),
            id("memory", "health-1"),
            id("substack", "secret-1"),
        ];
        let hits = |s: &Store| {
            let mut found: Vec<String> = s
                .search("lantern", 20)
                .unwrap()
                .into_iter()
                .map(|h| h.episode_id)
                .collect();
            found.sort();
            found
        };
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        // no filter, vault locked: everything but the vault
        assert_eq!(hits(&store), sorted(all_ids[..4].to_vec()));

        let filter = store
            .compartment_filter(&[
                "area:work".into(),
                "source:substack".into(),
                "project:Launch".into(),
            ])
            .unwrap();
        let expected = sorted(all_ids[..3].to_vec());
        let scope = {
            let _g = crate::store::enter_compartments(filter.clone());
            assert_eq!(
                hits(&store),
                expected,
                "work, the substack post, the Project's plan"
            );
            assert!(
                store.episode(&all_ids[3]).unwrap().is_none(),
                "health is outside"
            );
            assert!(
                store.episode(&all_ids[4]).unwrap().is_none(),
                "a private substack post stays in the vault"
            );
            assert!(store.read_query("SELECT id FROM episodes", 5).is_err());
            crate::store::capture_read_scope()
        };
        // the SQL and the Rust twin agree on every memory
        let labels = store.episode_labels(&all_ids).unwrap();
        let admitted: Vec<String> = labels
            .iter()
            .filter(|l| filter.admits(l))
            .filter_map(|l| l.id.clone())
            .collect();
        assert_eq!(sorted(admitted), expected);
        // another thread reads inside the scope it was handed — and only then
        let s2 = store.clone();
        let in_scope = std::thread::spawn(move || {
            let _g = scope.enter();
            hits(&s2)
        })
        .join()
        .unwrap();
        assert_eq!(in_scope, expected);
        let s3 = store.clone();
        let plain = std::thread::spawn(move || hits(&s3)).join().unwrap();
        assert_eq!(
            plain.len(),
            4,
            "a thread not handed the scope reads unfiltered"
        );

        // one compartment at a time
        for (label, want) in [
            ("source:substack".to_string(), vec![all_ids[0].clone()]),
            ("project:Launch".to_string(), vec![all_ids[1].clone()]),
            ("health".to_string(), vec![all_ids[3].clone()]),
            ("project:No Such Project".to_string(), vec![]),
            // a Project's name is matched exactly, as entity names are
            ("project:launch".to_string(), vec![]),
        ] {
            let f = store
                .compartment_filter(std::slice::from_ref(&label))
                .unwrap();
            let _g = crate::store::enter_compartments(f);
            assert_eq!(hits(&store), want, "{label}");
        }

        // two limits at once (a key's own and its agent's clearance): what
        // both admit, in SQL and in Rust alike
        let both = store
            .compartment_filter(&["source:substack".into()])
            .unwrap()
            .and(CompartmentFilter::areas_only(&["personal".into()]));
        let admitted: Vec<String> = labels
            .iter()
            .filter(|l| both.admits(l))
            .filter_map(|l| l.id.clone())
            .collect();
        assert_eq!(admitted, vec![all_ids[0].clone()]);
        let _g = crate::store::enter_compartments(both);
        assert_eq!(hits(&store), vec![all_ids[0].clone()]);
        let none = CompartmentFilter::areas_only(&["work".into()])
            .and(CompartmentFilter::areas_only(&["health".into()]));
        assert!(!none.admits_area("work") && !none.admits_area("health"));
        let _g = crate::store::enter_compartments(none);
        assert!(hits(&store).is_empty());
    }

    /// A Project compartment widens to another Project only when the
    /// owner put it there: a `contains` edge an outside writer's import
    /// asserts (or asserts again after the owner took it out), or a key's
    /// attach, admits none of the other Project's memories.
    #[test]
    fn test_only_the_owners_attach_widens_a_project_compartment() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = |name: &str| EntityRef {
            entity_type: "Project".into(),
            name: name.into(),
            role: "about".into(),
            attributes: vec![],
        };
        let ingest = |actor: &str, draft: EpisodeDraft| {
            store
                .apply_batch(
                    &home,
                    &IngestBatch {
                        actor: actor.into(),
                        session_id: None,
                        episodes: vec![draft],
                    },
                )
                .unwrap();
        };
        // the owner's memories: one of Launch, one of Harbor (health)
        ingest(
            "human:dashboard",
            draft("launch-1", "memory", "work", vec![project("Launch")]),
        );
        ingest(
            "human:dashboard",
            draft("harbor-1", "memory", "health", vec![project("Harbor")]),
        );
        let launch = store.entity_by_name("Launch").unwrap().unwrap().id;
        let harbor = store.entity_by_name("Harbor").unwrap().unwrap().id;
        let harbor_memory = crate::ids::episode_id("memory", "harbor-1");
        let sees_harbor = || {
            let filter = store
                .compartment_filter(&["project:Launch".to_string()])
                .unwrap();
            let label = store
                .episode_labels(std::slice::from_ref(&harbor_memory))
                .unwrap();
            let in_rust = filter.admits(&label[0]);
            let _in = crate::store::enter_compartments(filter);
            let in_sql = store.episode(&harbor_memory).unwrap().is_some();
            assert_eq!(in_rust, in_sql, "the two twins agree");
            in_sql
        };
        assert!(!sees_harbor());

        // an attach recorded before v74: the route wrote the actor the
        // request named, so its `human:` proves nothing — it counts for
        // nothing until the owner attaches again
        {
            let conn = store.lock();
            conn.execute(
                "INSERT INTO edges (id, src, relation, dst, strength, scope, t_valid, t_created)
                 VALUES ('ed_legacy', ?1, 'contains', ?2, 1.0, 'work', ?3, ?3)",
                rusqlite::params![launch, harbor, now_utc()],
            )
            .unwrap();
            record_mutation(
                &conn,
                &Actor::new("human:dashboard"),
                "project_attach",
                &format!("project_attach:{launch}:{harbor}"),
                &json!({"project": launch, "child": harbor}),
            )
            .unwrap();
        }
        assert_eq!(store.project_detail(&launch).unwrap().len(), 1, "the edge");
        assert!(!sees_harbor(), "an attach from before v74 widens nothing");
        store
            .detach_from_project(&Actor::new("human:dashboard"), &launch, &harbor)
            .unwrap();

        // an outside writer's import says Launch contains Harbor
        let mut claim = draft(
            "claim-1",
            "memory",
            "work",
            vec![project("Launch"), project("Harbor")],
        );
        claim.edges = vec![crate::ingest::EdgeAssertion {
            src: 0,
            relation: "contains".into(),
            dst: 1,
        }];
        ingest("agent:key:integration", claim.clone());
        assert_eq!(store.project_detail(&launch).unwrap().len(), 1, "the edge");
        assert!(!sees_harbor(), "an import's edge widens nothing");
        // nor does an attach by a key that isn't the owner's
        store
            .attach_to_project(&Actor::new("agent:key:integration"), &launch, &harbor)
            .unwrap();
        assert!(!sees_harbor());

        // the owner's attach does
        store
            .attach_to_project(&Actor::new("human:dashboard"), &launch, &harbor)
            .unwrap();
        assert!(sees_harbor());
        // a later attach by someone else is the latest word: no longer
        store
            .attach_to_project(&Actor::new("agent:key:integration"), &launch, &harbor)
            .unwrap();
        assert!(!sees_harbor());
        store
            .attach_to_project(&Actor::new("human:dashboard"), &launch, &harbor)
            .unwrap();
        assert!(sees_harbor());

        // the owner takes it out; an import asserting it again doesn't
        // put it back
        store
            .detach_from_project(&Actor::new("human:dashboard"), &launch, &harbor)
            .unwrap();
        assert!(!sees_harbor());
        claim.source_ref = "claim-2".into();
        ingest("agent:key:integration", claim);
        assert_eq!(
            store.project_detail(&launch).unwrap().len(),
            1,
            "live again"
        );
        assert!(!sees_harbor());
    }

    /// A Project compartment means the same Project on every node: the
    /// clearance names it by its name, and each node finds its own entity
    /// for that name (the ids differ per node). A name a node doesn't hold
    /// admits nothing there.
    #[test]
    fn test_a_project_compartment_means_the_same_project_on_every_node() {
        let project = EntityRef {
            entity_type: "Project".into(),
            name: "Harbor Launch".into(),
            role: "about".into(),
            attributes: vec![],
        };
        let node = || {
            let tmp = tempfile::tempdir().unwrap();
            let home = crate::paths::Home::at(tmp.path());
            home.init().unwrap();
            let store = Store::open_in_memory().unwrap();
            store
                .apply_batch(
                    &home,
                    &IngestBatch {
                        actor: "human:dashboard".into(),
                        session_id: None,
                        episodes: vec![draft("plan-1", "memory", "family", vec![project.clone()])],
                    },
                )
                .unwrap();
            (store, tmp)
        };
        let (a, _ta) = node();
        let (b, _tb) = node();
        let plan = crate::ids::episode_id("memory", "plan-1");
        let id_on = |s: &Store| s.entity_by_name("Harbor Launch").unwrap().unwrap().id;
        assert_ne!(id_on(&a), id_on(&b), "each node minted its own id");
        let owner = Actor::new("human:dashboard");
        let agent = a
            .save_agent(
                &owner,
                None,
                &super::super::agents::AgentIn {
                    name: "Planner".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: None,
                },
            )
            .unwrap();
        let chosen = Clearance::check(&json!({
            "memory": "compartments", "compartments": ["project:Harbor Launch"]
        }))
        .unwrap();
        a.agent_clearance_set(&owner, &agent.id, &chosen).unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        for store in [&a, &b] {
            let resolved = store.resolve_clearance(&agent.id).unwrap();
            let labels = store.episode_labels(std::slice::from_ref(&plan)).unwrap();
            assert!(flow_check(&labels, &resolved, Channel::Read).is_ok());
            let ReadAccess::Within(filter) = resolved.read_access() else {
                panic!("a compartment-limited agent");
            };
            let _in = crate::store::enter_compartments(filter);
            assert!(store.episode(&plan).unwrap().is_some());
        }
        // a node that holds no Project of that name: nothing through it
        let c = Store::open_in_memory().unwrap();
        c.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let resolved = c.resolve_clearance(&agent.id).unwrap();
        assert!(matches!(resolved.read_access(), ReadAccess::Within(f) if f.admits_nothing()));
    }

    /// The owner's attach is found after either Project is merged: it was
    /// recorded under the ids of its day, and the `contains` edge still
    /// starts at the Project merged away — a merge since neither drops the
    /// repo from the compartment nor revives one the owner took out.
    #[test]
    fn test_an_owners_attach_holds_across_a_merge() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = |name: &str| EntityRef {
            entity_type: "Project".into(),
            name: name.into(),
            role: "about".into(),
            attributes: vec![],
        };
        let owner = Actor::new("human:dashboard");
        for (r, area, name) in [
            ("launch-1", "work", "Launch"),
            ("harbor-1", "health", "Harbor"),
            ("next-1", "work", "Launch Next"),
            ("dock-1", "family", "Dock"),
        ] {
            store
                .apply_batch(
                    &home,
                    &IngestBatch {
                        actor: "human:dashboard".into(),
                        session_id: None,
                        episodes: vec![draft(r, "memory", area, vec![project(name)])],
                    },
                )
                .unwrap();
        }
        let id = |name: &str| store.entity_by_name(name).unwrap().unwrap().id;
        let (launch, harbor, next, dock) =
            (id("Launch"), id("Harbor"), id("Launch Next"), id("Dock"));
        let harbor_memory = crate::ids::episode_id("memory", "harbor-1");
        let sees_harbor = |name: &str| {
            let filter = store
                .compartment_filter(&[format!("project:{name}")])
                .unwrap();
            let label = store
                .episode_labels(std::slice::from_ref(&harbor_memory))
                .unwrap();
            let in_rust = filter.admits(&label[0]);
            let _in = crate::store::enter_compartments(filter);
            let in_sql = store.episode(&harbor_memory).unwrap().is_some();
            assert_eq!(in_rust, in_sql, "the two twins agree");
            in_sql
        };
        store.attach_to_project(&owner, &launch, &harbor).unwrap();
        assert!(sees_harbor("Launch"));
        // the owner merges Launch into Launch Next: Harbor stays under it,
        // by either name
        store
            .merge_entities(&owner, &next, &launch, 1.0, "the same project")
            .unwrap();
        assert!(sees_harbor("Launch Next"));
        assert!(sees_harbor("Launch"));
        // the repo merged into another entity: still the owner's attach
        store
            .merge_entities(&owner, &dock, &harbor, 1.0, "the same repo")
            .unwrap();
        assert!(sees_harbor("Launch Next"));
        // the owner takes it out after the merges: out
        store.detach_from_project(&owner, &next, &dock).unwrap();
        assert!(!sees_harbor("Launch Next"));
    }

    /// CHANGING WHOM AN AGENT MAY MESSAGE, OR ITS BOARDS, keeps the identity
    /// of its clearance (`clearance_identity`) on every node: its running
    /// tasks still count as started under the clearance it holds. A change
    /// to what it may read gives it another.
    #[test]
    fn test_a_talk_or_boards_change_keeps_the_clearance_identity() {
        let store = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = store
            .save_agent(
                &owner,
                None,
                &super::super::agents::AgentIn {
                    name: "Researcher".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: None,
                },
            )
            .unwrap();
        let set = |raw: Value| {
            store
                .agent_clearance_set(&owner, &agent.id, &Clearance::check(&raw).unwrap())
                .unwrap()
        };
        set(json!({"memory": "compartments", "compartments": ["area:work"]}));
        let task = store
            .create_agent_task(
                &owner,
                None,
                Some(&agent.id),
                "coordinate",
                "brief",
                &[],
                None,
                false,
            )
            .unwrap();
        store
            .start_agent_task_run(&owner, &task.id, "claude_code", None, None)
            .unwrap();
        let identity = |store: &Store| {
            let (raw, at) = store.agent_clearance_stored(&agent.id).unwrap().unwrap();
            clearance_identity(&raw, &at)
        };
        let started = identity(&store);
        assert!(store.agent_runs_under_its_clearance(&agent.id).unwrap());
        set(
            json!({"memory": "compartments", "compartments": ["area:work"],
                   "talk": ["owner", "ag_peer1"], "boards": ["launch"]}),
        );
        set(
            json!({"memory": "compartments", "compartments": ["area:work"],
                   "talk": ["owner"]}),
        );
        assert_eq!(identity(&store), started);
        assert!(store.agent_runs_under_its_clearance(&agent.id).unwrap());
        assert!(store
            .agent_task_clearance_unchanged(&task.id)
            .unwrap()
            .is_some());
        // a peer that takes the clearance names the same one
        let peer = Store::open_in_memory().unwrap();
        peer.agents_sync_apply(&store.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(identity(&peer), started);
        // what it may read changes: another clearance
        set(
            json!({"memory": "compartments", "compartments": ["area:health"],
                   "talk": ["owner"]}),
        );
        assert_ne!(identity(&store), started);
        assert!(!store.agent_runs_under_its_clearance(&agent.id).unwrap());
        // a stored memory stamp past the clearance's own is never believed
        let (raw, at) = store.agent_clearance_stored(&agent.id).unwrap().unwrap();
        let mut forged: Value = serde_json::from_str(&raw).unwrap();
        forged["memory_at"] = json!("9999-01-01T00:00:00Z");
        assert!(clearance_identity(&forged.to_string(), &at).starts_with(&format!("{at}#")));
    }

    #[test]
    fn test_clearance_is_journaled_and_syncs_to_a_peer() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = a
            .save_agent(
                &owner,
                None,
                &super::super::agents::AgentIn {
                    name: "Researcher".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: None,
                },
            )
            .unwrap();
        // a new agent starts with no memory, stored (v77)
        assert_eq!(a.agent_clearance(&agent.id).unwrap(), Clearance::nothing());
        assert!(a.agent_clearance_is_set(&agent.id).unwrap());
        assert!(a
            .agent_clearance_set(&owner, "ag_nobody", &Clearance::nothing())
            .is_err());
        let narrow = Clearance::check(&json!({
            "memory": "compartments", "compartments": ["source:substack"],
            "talk": [agent.id.clone(), "ag_peer1"], "boards": ["launch"]
        }))
        .unwrap();
        let stored = a.agent_clearance_set(&owner, &agent.id, &narrow).unwrap();
        assert_eq!(stored.talk, vec!["ag_peer1"], "an agent never lists itself");
        // journaled with the policy row, by its writer
        let journaled: i64 = a
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM op_journal WHERE entity_kind = 'governance'
                 AND entity_id = ?1 AND actor = 'human:dashboard' AND post_image LIKE '%substack%'",
                [&agent.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(journaled, 1);
        // a policy override beside it keeps it
        a.set_policy(&owner, &agent.id, &json!({"modes": {"read": "auto"}}))
            .unwrap();
        assert_eq!(a.agent_clearance(&agent.id).unwrap(), stored);

        // it reaches the peer on the agents leg
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_clearance(&agent.id).unwrap(), stored);
        assert_eq!(
            b.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto"
        );
        // an older peer's newer policy row (no clearance column) leaves it
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let older = json!({"governance": [{"id": agent.id, "policy": "{\"modes\":{\"read\":\"ask\"}}",
            "updated_at": crate::time::now_utc()}]});
        b.agents_sync_apply(&older).unwrap();
        assert_eq!(
            b.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "ask"
        );
        assert_eq!(
            b.agent_clearance(&agent.id).unwrap(),
            stored,
            "an older node's write never widens a clearance back to the default"
        );
        // a stored clearance that can't be read is no clearance at all
        b.lock()
            .execute(
                "UPDATE governance SET clearance = 'garbage' WHERE id = ?1",
                [&agent.id],
            )
            .unwrap();
        assert_eq!(b.agent_clearance(&agent.id).unwrap(), Clearance::nothing());
    }

    /// A clearance and the policy beside it each win or lose by their own
    /// stamp: a policy edit made on another node, later, over a row that
    /// never held the clearance, leaves the clearance as it is — and a
    /// clearance change never takes a newer policy back.
    #[test]
    fn test_a_policy_edit_elsewhere_never_undoes_a_clearance() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = a
            .save_agent(
                &owner,
                None,
                &super::super::agents::AgentIn {
                    name: "Researcher".into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: None,
                },
            )
            .unwrap();
        b.adopt_agent(&owner, &agent).unwrap();
        // node A narrows the agent
        let narrow = Clearance::check(&json!({
            "memory": "compartments", "compartments": ["area:work"]
        }))
        .unwrap();
        let narrow = a.agent_clearance_set(&owner, &agent.id, &narrow).unwrap();
        // before that reaches B, the owner changes its policy there, later
        b.set_policy(&owner, &agent.id, &json!({"modes": {"read": "auto"}}))
            .unwrap();
        b.lock()
            .execute(
                "UPDATE governance SET updated_at = '2099-01-01T00:00:00Z' WHERE id = ?1",
                [&agent.id],
            )
            .unwrap();
        // B's row reaches A: its policy, not its missing clearance
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.agent_clearance(&agent.id).unwrap(), narrow);
        assert_eq!(
            a.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto"
        );
        // A's row reaches B: its clearance, and B keeps its newer policy
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_clearance(&agent.id).unwrap(), narrow);
        assert_eq!(
            b.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto"
        );
        // a later clearance change on B wins on A, inside the same second too
        let none = b
            .agent_clearance_set(&owner, &agent.id, &Clearance::nothing())
            .unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.agent_clearance(&agent.id).unwrap(), none);
        // and an older copy of the clearance never comes back
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_clearance(&agent.id).unwrap(), none);
    }

    /// v77: a new agent starts with no memory, stored with it; the agents a
    /// node hosts when it upgrades keep what they read (the whole record,
    /// or their legacy key areas), under the oldest stamp; an agent known
    /// there only from the directory is left to its host — so a node that
    /// upgrades late never widens an agent made since, and the host's word
    /// and the owner's later choice reach every node.
    #[test]
    fn test_new_agents_start_with_no_memory_and_hosted_ones_keep_theirs() {
        let owner = Actor::new("human:dashboard");
        let made = |store: &Store, name: &str, config: Value| {
            store
                .save_agent(
                    &owner,
                    None,
                    &super::super::agents::AgentIn {
                        name: name.into(),
                        harness: "claude_code".into(),
                        config,
                        enabled: None,
                    },
                )
                .unwrap()
        };
        let stamp = |store: &Store, id: &str| -> Option<String> {
            store
                .lock()
                .query_row(
                    "SELECT clearance_at FROM governance WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap()
        };

        // the host, already upgraded, makes an agent: none, stored, under
        // the oldest stamp
        let host = Store::open_in_memory().unwrap();
        let fresh = made(&host, "Fresh", json!({}));
        assert_eq!(
            host.agent_clearance(&fresh.id).unwrap(),
            Clearance::nothing()
        );
        assert!(host.agent_clearance_is_set(&fresh.id).unwrap());
        assert_eq!(
            stamp(&host, &fresh.id).as_deref(),
            Some(DEFAULT_CLEARANCE_STAMP)
        );
        host.publish_agent(&fresh, "nd_host", "Host", false)
            .unwrap();

        // a node still on v76: hosts two agents from before (neither with a
        // clearance stored), one the owner already chose for, and knows
        // the new one only from the directory, its governance row holding
        // no clearance (a policy the owner set there before it arrived)
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("hearthloom.db");
        let (plain, legacy, chosen) = {
            let late = Store::open(&path).unwrap();
            let plain = made(&late, "Plain", json!({}));
            let legacy = made(&late, "Legacy", json!({"areas": ["work"]}));
            let chosen = made(&late, "Chosen", json!({}));
            let substack = Clearance::check(&json!({
                "memory": "compartments", "compartments": ["source:substack"]
            }))
            .unwrap();
            late.agent_clearance_set(&owner, &chosen.id, &substack)
                .unwrap();
            late.agents_sync_apply(&json!({"directory": [{
                "agent_id": fresh.id, "node_id": "nd_host", "node_name": "Host",
                "name": "Fresh", "harness": "claude_code", "enabled": 1, "removed": 0,
                "updated_at": crate::time::now_utc()}]}))
                .unwrap();
            let conn = late.lock();
            conn.execute(
                "INSERT INTO governance (id, policy, updated_at) VALUES (?1, '{}', ?2)",
                rusqlite::params![fresh.id, "2026-01-01T00:00:00Z"],
            )
            .unwrap();
            // as v76 stored them: no clearance for what nobody chose
            for id in [&plain.id, &legacy.id] {
                conn.execute(
                    "UPDATE governance SET clearance = NULL, clearance_at = NULL WHERE id = ?1",
                    [id],
                )
                .unwrap();
            }
            conn.execute_batch("PRAGMA user_version = 76;").unwrap();
            drop(conn);
            (plain, legacy, chosen)
        };
        let late = Store::open(&path).unwrap();
        assert_eq!(late.agent_clearance(&plain.id).unwrap(), Clearance::all());
        assert_eq!(
            late.agent_clearance(&legacy.id).unwrap(),
            Clearance::check(&json!({"memory": "compartments", "compartments": ["area:work"]}))
                .unwrap(),
            "a key limited to areas before clearances keeps them"
        );
        for id in [&plain.id, &legacy.id] {
            assert_eq!(stamp(&late, id).as_deref(), Some(DEFAULT_CLEARANCE_STAMP));
        }
        assert_eq!(
            late.agent_clearance(&chosen.id).unwrap().compartments,
            vec!["source:substack"],
            "what the owner chose stays"
        );
        assert!(
            !late.agent_clearance_is_set(&fresh.id).unwrap(),
            "an agent known only from the directory: its host decides"
        );
        assert_eq!(
            late.agent_clearance(&fresh.id).unwrap(),
            Clearance::nothing()
        );
        // made after the upgrade: none
        let newer = made(&late, "Newer", json!({"areas": ["work"]}));
        assert_eq!(
            late.agent_clearance(&newer.id).unwrap(),
            Clearance::nothing()
        );

        // the late node's rows never widen the new agent at its host; the
        // host's stored none reaches the late node
        late.publish_agent(&plain, "nd_late", "Late", false)
            .unwrap();
        host.agents_sync_apply(&late.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(
            host.agent_clearance(&fresh.id).unwrap(),
            Clearance::nothing()
        );
        late.agents_sync_apply(&host.agents_sync_export("").unwrap())
            .unwrap();
        assert!(late.agent_clearance_is_set(&fresh.id).unwrap());
        assert_eq!(
            late.agent_clearance(&fresh.id).unwrap(),
            Clearance::nothing()
        );
        // the kept defaults travel too, and the owner's choice made anywhere
        // wins over them and over a new agent's none
        assert_eq!(host.agent_clearance(&plain.id).unwrap(), Clearance::all());
        let raised = host
            .agent_clearance_set(&owner, &fresh.id, &Clearance::all())
            .unwrap();
        let lowered = host
            .agent_clearance_set(&owner, &plain.id, &Clearance::nothing())
            .unwrap();
        late.agents_sync_apply(&host.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(late.agent_clearance(&fresh.id).unwrap(), raised);
        assert_eq!(late.agent_clearance(&plain.id).unwrap(), lowered);
    }

    /// A file an earlier build of this change opened is at v76 (it numbered
    /// the migration so) and has had it: an agent with no clearance stored
    /// there — one moved in from an older node — still reads none when this
    /// build opens the file, never `all`.
    #[test]
    fn test_a_file_the_earlier_numbering_migrated_is_not_widened() {
        let owner = Actor::new("human:dashboard");
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("hearthloom.db");
        let (made, moved) = {
            let store = Store::open(&path).unwrap();
            let save = |name: &str| {
                store
                    .save_agent(
                        &owner,
                        None,
                        &super::super::agents::AgentIn {
                            name: name.into(),
                            harness: "claude_code".into(),
                            config: json!({}),
                            enabled: None,
                        },
                    )
                    .unwrap()
            };
            let made = save("Made");
            let moved = save("Moved");
            let conn = store.lock();
            // as a move from an older node left it: no clearance stored
            conn.execute(
                "UPDATE governance SET clearance = NULL, clearance_at = NULL WHERE id = ?1",
                [&moved.id],
            )
            .unwrap();
            conn.execute_batch("PRAGMA user_version = 76;").unwrap();
            drop(conn);
            (made, moved)
        };
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.agent_clearance(&made.id).unwrap(),
            Clearance::nothing()
        );
        assert!(!store.agent_clearance_is_set(&moved.id).unwrap());
        assert_eq!(
            store.agent_clearance(&moved.id).unwrap(),
            Clearance::nothing()
        );
    }

    #[test]
    fn test_taint_labels_are_recorded_on_a_task_and_sync() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let actor = Actor::new("system:ask");
        let first = ContentLabel {
            kind: "episode".into(),
            id: Some("ep_0123456789abcdef".into()),
            area: Some("work".into()),
            source: Some("imessage".into()),
            writer: Some("adapter:imessage".into()),
            outside: true,
            ..Default::default()
        };
        let task = a
            .create_agent_task_labelled(
                &actor,
                None,
                None,
                "summarise it",
                "summarise it",
                &["read".into()],
                Some("imported content (ep_0123456789abcdef)"),
                false,
                &[first.clone(), first.clone()],
                Some("cut back"),
                &[ContentLabel::owner_words("summarise it")],
            )
            .unwrap();
        assert_eq!(task.taint_labels, vec![first.clone()], "each label once");
        assert_eq!(task.brief_limited.as_deref(), Some("cut back"));
        let web = ContentLabel::outside("a web page (https://example.com/a)", true);
        // already tainted: the reason stays, the label is added
        assert!(!a
            .taint_agent_task(&task.id, "a web page", Some(&web))
            .unwrap());
        let task = a.agent_task(&task.id).unwrap().unwrap();
        assert_eq!(
            task.tainted.as_deref(),
            Some("imported content (ep_0123456789abcdef)")
        );
        assert_eq!(task.taint_labels, vec![first, web]);
        // decide reads the reason, never the labels: no behaviour change
        let p = super::super::agents::Policy::preset("delegate").unwrap();
        assert!(matches!(
            super::super::agents::decide(&p, "read", task.tainted.as_deref()),
            super::super::agents::Decision::Ask(_)
        ));
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        let there = b.agent_task(&task.id).unwrap().unwrap();
        assert_eq!(there.taint_labels, task.taint_labels);
        assert_eq!(there.brief_limited.as_deref(), Some("cut back"));
        assert_eq!(there.brief_labels, task.brief_labels, "brief labels sync");
        assert_eq!(there.brief_labels.len(), 1);
    }
}
