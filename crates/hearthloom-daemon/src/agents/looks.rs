//! WHAT AN AGENT OR A CONNECTED APP LOOKS UP BESIDE ITS MEMORIES: the live
//! notes, tasks and goals, agents and their jobs, sources read in place, and
//! AI usage — each a kind of data the owner turned on for it (core
//! `store/sees.rs`, THE ONE TABLE).
//!
//! ONE LOOKUP FOR EVERY WAY IN: its Ask (`rlm.rs`, the restricted handles),
//! its direct MCP reads (`mcp.rs`, `search`/`fetch`) and the owner's preview
//! of a connection all call `look`, under the same access — so what the
//! preview shows is what the connection gets, and a kind can't be off for
//! one and on for another. It READS ONLY: nothing here starts, approves,
//! stops, counts or marks anything.
//!
//! - A kind that is off refuses (`Refused::Off`) before anything is read,
//!   saying where the owner turns it on; the way in records it for the card
//!   (`note_refused`), node-local, never what was asked.
//! - The vault never shows, whoever's is open: a row marked private is left
//!   out by the request's own read scope (its viewer never unlocks) and a
//!   job born of a vault-open ask is never listed.
//! - COMPARTMENTS APPLY INSIDE EACH KIND (`Live::areas`): notes, tasks and
//!   goals by their life area; a job's words by the area of the to-do it
//!   came from or of its report, and by every content label it carries
//!   (`flow_check`); a source only when it is named. What has no area this
//!   build can tell is not shown.
//! - What agents told the owner (`messages`) shows as their jobs do: the
//!   moment to one that sees agents, the words only where its jobs' reports
//!   show, and of an approval or a message in the inbox never the words.
//! - Another agent's messages to agents, its brief, its approvals' contents and what
//!   it may do are shown by no look.
//! - Raw SQL and a source's numbers (`vquery`) are not looks.

use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use hearthloom_core::store::{
    and_list, flow_check, kinds_in_both, kinds_seen, seen_kind, Actor, AgentLogRow, AgentRow,
    Channel, Clearance, CompartmentFilter, ContentLabel, KindSeen, MemoryLevel, NoteMark,
    ReadScope, Sees, TaskNote, TaskRow, VirtualSourceDef, AGENT_WORDS,
};
use serde_json::{json, Value};

use super::agent_log::{self, Viewer};
use super::clearance::{KeyAccess, KeyReads};
use super::coordinator::line;
use super::jobs::{self, Job};
use super::orders::Hosts;
use crate::AppState;

/// What a request by an agent's key sees beside its memories: resolved with
/// its access, once per request (`clearance::key_access`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Live {
    pub sees: Sees,
    pub clearance: Clearance,
    /// A second limit that holds too, for one that answers under two: `clearance`
    /// is then the one with less memory.
    pub within: Option<Clearance>,
    /// The life areas its notes, tasks and goals keep to (None = every one
    /// but the vault).
    pub areas: Option<CompartmentFilter>,
    /// An agent answers with this, in its own channel.
    pub answering: Option<Box<Answering>>,
}

/// AN AGENT THAT ANSWERS THE OWNER in its own channel (`clearance::
/// answers_as`). Its own jobs and messages go by what the channel may show
/// alone: cleared for nothing, it could otherwise not tell of its own work.
/// Any other agent's go by both limits, as all else it reads does.
#[derive(Debug, Clone, PartialEq)]
pub struct Answering {
    pub agent: String,
    /// What the channel may show.
    pub channel: KeyAccess,
    /// What both may.
    pub others: KeyAccess,
}

impl KeyAccess {
    /// WHOSE LIMITS an agent's jobs and messages go by (`Answering`); for
    /// anyone else who reads them, the reader's own.
    fn for_work_of(&self, agent: Option<&str>) -> &KeyAccess {
        match &self.live.answering {
            None => self,
            Some(a) if agent == Some(a.agent.as_str()) => &a.channel,
            Some(a) => &a.others,
        }
    }

    /// Does any of them show? To a reader let to the kind at all, yes; not to
    /// an agent in its own channel that isn't let to another's.
    pub(super) fn sees_work_of(&self, agent: Option<&str>) -> bool {
        self.live.answering.is_none() || self.for_work_of(agent).live.sees.on("agents")
    }
}

/// What an agent in its own channel is told of the work it isn't shown, in
/// its instructions and with each such lookup.
pub fn others_work_kept(access: &KeyAccess) -> Option<&'static str> {
    let a = access.live.answering.as_ref()?;
    let its = a.channel.live.sees.level("agents");
    match a.others.live.sees.level("agents") {
        others if others == its => None,
        "off" => Some(
            "Only your own jobs and messages show here. What their other agents do is switched \
             off for you: they can turn it on in Hearthloom, on your page under Agents.",
        ),
        _ => Some("Of their other agents only where jobs stand shows, not what they reported."),
    }
}

/// One lookup: its handle, the kind of data it reads, and how it is called.
pub struct Look {
    pub handle: &'static str,
    pub kind: &'static str,
    pub usage: &'static str,
}

/// EVERY LOOKUP, with its kind. A handle that isn't here isn't run.
pub const LOOKS: &[Look] = &[
    Look {
        handle: "notes",
        kind: "notes",
        usage: "notes {query} the person's notes as they are now: id | changed | title | start; \
                notes {id} one whole note (nt_…)",
    },
    Look {
        handle: "tasks",
        kind: "tasks",
        usage: "tasks {query?, status?: open|backlog|done} their to-dos and goals as they are \
                now; tasks {id} one (tk_… or in_…)",
    },
    Look {
        handle: "agents",
        kind: "agents",
        usage: "agents {} which agents they have, where each runs and what it is on; agents {id} \
                one (ag_…)",
    },
    Look {
        handle: "messages",
        kind: "agents",
        usage: "messages {agent?, moment?: started|finished|didnt_finish|needs_you|note} what \
                agents told the person, newest first; messages {id} one (al_…)",
    },
    Look {
        handle: "jobs",
        kind: "agents",
        usage: "jobs {agent?, state?: going|waiting|finished|failed} what agents were given and \
                where each job stands, newest first; jobs {id} one job's history (at_…)",
    },
    Look {
        handle: "origin",
        kind: "origin",
        usage: "origin {} the mail archives, files and accounts read where they are kept; \
                origin {query, source?} searches them; origin {id} opens one result (or:…)",
    },
    Look {
        handle: "usage",
        kind: "usage",
        usage: "usage {month?: YYYY-MM} what AI work used and roughly cost that month",
    },
];

/// The lookup with this name.
pub fn by_handle(handle: &str) -> Option<&'static Look> {
    LOOKS.iter().find(|l| l.handle == handle)
}

/// EVERYTHING OF ONE KIND that a query finds (what `search {in}` runs): each
/// of the kind's lookups, their answers together.
pub fn look_in(
    state: &AppState,
    access: &KeyAccess,
    kind: &str,
    query: &str,
) -> std::result::Result<Found, Refused> {
    let mut all: Option<Found> = None;
    // jobs before the agents that have them
    for l in LOOKS.iter().rev().filter(|l| l.kind == kind) {
        let mut args = json!({"query": query});
        // the rest of an agent's messages say what its jobs do, beside them
        if l.handle == "messages" {
            args["moment"] = json!(hearthloom_core::store::LOG_NOTE);
        }
        let found = look(state, access, l.handle, &args)?;
        match &mut all {
            None => all = Some(found),
            Some(all) => {
                let (before, more) = (all.items.len(), found.items.len());
                all.items.extend(found.items);
                all.labels.extend(found.labels);
                all.said.extend(found.said);
                all.asked.extend(found.asked);
                all.more |= found.more;
                all.total = all.total.max(before) + found.total.max(more);
            }
        }
    }
    all.ok_or_else(|| Refused::Failed(anyhow!("there is nothing to search in {kind:?}")))
}

/// The lookup an id belongs to.
pub fn by_id(id: &str) -> Option<&'static Look> {
    let handle = match id.split_once(['_', ':'])?.0 {
        "nt" => "notes",
        "tk" | "in" => "tasks",
        "ag" => "agents",
        "at" => "jobs",
        "al" => "messages",
        "or" => "origin",
        _ => return None,
    };
    by_handle(handle)
}

/// One thing a lookup found.
#[derive(Debug, Clone, Default)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub text: String,
    pub at: Option<String>,
}

/// What a lookup gives back.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub kind: &'static str,
    pub items: Vec<Item>,
    /// How fresh it is, and what isn't in it.
    pub note: String,
    /// What was read, for the taint and the brief of whoever reads it.
    pub labels: Vec<ContentLabel>,
    /// The jobs and messages whose own words were shown.
    pub said: Vec<String>,
    /// Those of which what they are about was shown: a job's request.
    pub asked: Vec<String>,
    /// How many there were, when it gives fewer (0: it gives them all).
    pub total: usize,
    /// There were more than it counted.
    pub more: bool,
}

impl Found {
    /// ITS NOTE, FOR A READER GIVEN THE FIRST `shown`: how fresh it is, what
    /// wasn't searched, and — whenever anything was left out — how many of
    /// how many these are. Every way in says it with this.
    pub fn says(&self, shown: usize) -> String {
        let total = self.total.max(self.items.len());
        let mut note = self.note.trim().to_string();
        if shown < total && !self.more {
            note.push_str(&format!(" These are the first {shown} of {total}."));
        } else if self.more {
            note.push_str(&format!(" These are the first {shown}; there may be more."));
        }
        note.trim().to_string()
    }
}

/// Why a lookup gave nothing.
#[derive(Debug)]
pub enum Refused {
    /// The kind is off for this reader.
    Off(&'static str),
    /// A source read in place gave nothing. Its own error can quote it, so
    /// only `UNREAD` is ever said; the source, to taint what read it.
    Unread(Box<ContentLabel>),
    Failed(anyhow::Error),
}

/// What is said when something kept in a source couldn't be opened — the
/// same whatever the source answered.
pub const UNREAD: &str = "That couldn't be opened: it isn't there, or its source isn't answering.";

impl From<anyhow::Error> for Refused {
    fn from(err: anyhow::Error) -> Self {
        Refused::Failed(err)
    }
}

impl Live {
    /// Every kind as this reader has it.
    pub fn kinds(&self) -> Vec<KindSeen> {
        match &self.within {
            Some(within) => kinds_in_both(&self.clearance, within, &self.sees),
            None => kinds_seen(&self.clearance, &self.sees),
        }
    }

    /// Is this kind on for it (memories and health by its clearance)?
    pub fn on(&self, kind: &str) -> bool {
        self.kinds()
            .iter()
            .any(|k| k.id == kind && k.level != "off")
    }
}

/// The longest a look may take: a source read in place can stop answering.
#[cfg(not(test))]
pub const LOOK_TIME: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(test)]
pub const LOOK_TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// RUN A LOOK OFF THE ASYNC RUNTIME, in the request's read scope and for at
/// most `limit`: a mount or a mail server that hangs costs one thread of
/// the blocking pool, never a worker every request needs. None: it took
/// longer, or died.
pub async fn aside<R: Send + 'static>(
    limit: std::time::Duration,
    run: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    let deadline = std::time::Instant::now() + limit;
    let job = crate::scoped::spawn_blocking(move || {
        let _deadline = hearthloom_core::store::enter_query_deadline(deadline);
        run()
    });
    tokio::time::timeout(limit, job).await.ok()?.ok()
}

/// The titles of what an answer cites that a look showed, as this reader
/// sees each now: those read in time (`aside`), the rest left out.
pub async fn titles_of(
    state: &AppState,
    access: &KeyAccess,
    ids: Vec<String>,
) -> BTreeMap<String, String> {
    let titles = std::sync::Arc::new(std::sync::Mutex::new(BTreeMap::new()));
    if ids.is_empty() {
        return BTreeMap::new();
    }
    let (state, access, into) = (state.clone(), access.clone(), titles.clone());
    aside(LOOK_TIME / 3, move || {
        for id in ids {
            if let Some(title) = title_of(&state, &access, &id) {
                into.lock().unwrap().insert(id, title);
            }
        }
    })
    .await;
    let titles = titles.lock().unwrap();
    titles.clone()
}

/// The title of one thing by its id, as this reader sees it now. Reads
/// sources: only off the runtime (`titles_of`).
fn title_of(state: &AppState, access: &KeyAccess, id: &str) -> Option<String> {
    let l = by_id(id)?;
    look(state, access, l.handle, &json!({"id": id}))
        .ok()?
        .items
        .into_iter()
        .next()
        .map(|i| i.title)
}

/// The life areas the kinds without a source or a Project keep to: the
/// clearance's own filter, or — for one cleared for no memory — every area
/// but health, which is a kind of its own and off with it.
pub fn areas_of(clearance: &Clearance, reads: &KeyReads) -> Option<CompartmentFilter> {
    match (clearance.memory, reads) {
        (_, KeyReads::Refused(_)) => Some(CompartmentFilter::default()),
        (MemoryLevel::None, _) => Some(CompartmentFilter::areas_only(
            &hearthloom_core::store::areas_but_health(),
        )),
        (_, KeyReads::Unlimited) => None,
        (_, KeyReads::Within(filter)) => Some(filter.clone()),
    }
}

/// Where the owner turns kinds on, for this agent.
pub fn where_to_turn_on(state: &AppState, agent: &str) -> &'static str {
    if agent.starts_with(super::clearance::CHANNEL) {
        return "in Hearthloom, under Integrations";
    }
    let app = state
        .store
        .agent(agent)
        .ok()
        .flatten()
        .is_some_and(|a| super::is_connected_app(&a));
    if app {
        "in Hearthloom, under Agents → Connected apps"
    } else {
        "in Hearthloom, on this agent's page under Agents"
    }
}

/// What is said when these kinds are off.
pub fn off_words(state: &AppState, access: &KeyAccess, kinds: &[&str]) -> String {
    let mut by_setting: Vec<(&str, Vec<&str>)> = Vec::new();
    for kind in kinds {
        let whose = whose_setting(access, kind);
        match by_setting.iter_mut().find(|(w, _)| *w == whose) {
            Some((_, its)) => its.push(kind),
            None => by_setting.push((whose, vec![kind])),
        }
    }
    let said: Vec<String> = (by_setting.iter())
        .map(|(whose, kinds)| these_are_off(state, access, whose, kinds))
        .collect();
    said.join(" ")
}

/// Whose setting keeps this kind from this reader: its own, or for an agent
/// in its own channel the agent's, where the channel would show it.
fn whose_setting<'a>(access: &'a KeyAccess, kind: &str) -> &'a str {
    match &access.live.answering {
        Some(a) if a.channel.live.on(kind) => &a.agent,
        _ => access.agent.as_deref().unwrap_or(""),
    }
}

fn these_are_off(state: &AppState, access: &KeyAccess, whose: &str, kinds: &[&str]) -> String {
    let names: Vec<&str> = kinds
        .iter()
        .filter_map(|k| seen_kind(k))
        .map(|k| k.name)
        .collect();
    let why = access
        .live
        .kinds()
        .iter()
        .find(|k| kinds.contains(&k.id))
        .and_then(|k| k.why);
    match why {
        Some(why) => format!("This connection can't see {}: {why}", and_list(&names)),
        None => format!(
            "This connection can't see {}: that is switched off. The owner can turn it on {}.",
            and_list(&names),
            where_to_turn_on(state, whose)
        ),
    }
}

/* ————— what was refused ————— */

const REFUSED_KEY: &str = "agents.sees.refused.";

/// `note_refused`, for whoever's setting it is.
pub fn note_off(state: &AppState, access: &KeyAccess, kinds: &[&str]) {
    for kind in kinds {
        note_refused(state, whose_setting(access, kind), &[kind]);
    }
}

/// Remember that this agent wanted a kind that is off (how often, and when
/// last) — for its card. This node only; never what it asked.
pub fn note_refused(state: &AppState, agent: &str, kinds: &[&str]) {
    if kinds.is_empty() {
        return;
    }
    let key = format!("{REFUSED_KEY}{agent}");
    let mut held = refused_raw(state, agent);
    for kind in kinds.iter().filter(|k| seen_kind(k).is_some()) {
        let count = held
            .get(*kind)
            .and_then(|r| r["count"].as_u64())
            .unwrap_or(0);
        held.insert(
            kind.to_string(),
            json!({"count": count + 1, "at": hearthloom_core::time::now_utc()}),
        );
    }
    let _ = state
        .store
        .set_consolidation_state(&key, &json!(held).to_string());
}

fn refused_raw(state: &AppState, agent: &str) -> BTreeMap<String, Value> {
    state
        .store
        .consolidation_state(&format!("{REFUSED_KEY}{agent}"))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// What an agent wanted and didn't get, of the kinds still off.
pub fn refused_lately(state: &AppState, agent: &str, seen: &[KindSeen]) -> Vec<Value> {
    refused_raw(state, agent)
        .into_iter()
        .filter_map(|(kind, r)| {
            let k = seen.iter().find(|k| k.id == kind && k.level == "off")?;
            Some(json!({"kind": k.id, "name": k.name, "count": r["count"], "at": r["at"]}))
        })
        .collect()
}

/// THE KEY'S OTHER ROAD to notes and tasks: an agent's own key can read
/// those routes (never a connected app's). A kind the owner turned OFF is
/// refused there too; one never decided reads as it always did.
pub fn route_refused(
    state: &AppState,
    access: &KeyAccess,
    method: &str,
    path: &str,
) -> Option<String> {
    let under = |prefix: &str| path == prefix || path.starts_with(&format!("{prefix}/"));
    let kind = if under("/v1/notes") {
        "notes"
    } else if under("/v1/tasks") {
        "tasks"
    } else {
        return None;
    };
    let agent = access.agent.as_deref()?;
    if !method.eq_ignore_ascii_case("GET")
        || !access.live.sees.decided(kind)
        || access.live.sees.on(kind)
    {
        return None;
    }
    note_refused(state, agent, &[kind]);
    Some(off_words(state, access, &[kind]))
}

/// The kinds an agent's key still reads by that road though never decided:
/// its page says so beside the question.
fn through_its_key(state: &AppState, agent: &str, sees: &Sees) -> Vec<&'static str> {
    let grants = state
        .store
        .agent(agent)
        .ok()
        .flatten()
        .and_then(|a| a.key_id)
        .and_then(|key| state.store.api_key(&key).ok().flatten())
        .and_then(|key| key.grants);
    let Some(grants) = grants.filter(|g| !g.mcp_only) else {
        return Vec::new();
    };
    [
        ("notes", grants.notes.can_read()),
        ("tasks", grants.tasks.can_read()),
    ]
    .into_iter()
    .filter(|(kind, can)| *can && !sees.decided(kind))
    .map(|(kind, _)| kind)
    .collect()
}

/* ————— what the owner's screens show ————— */

/// Each kind with its levels, as the page's switches take them.
pub fn kinds_json(seen: &[KindSeen]) -> Vec<Value> {
    seen.iter()
        .map(|k| {
            let mut out = json!(k);
            out["levels"] = json!(seen_kind(k.id).map(|t| t.levels));
            out
        })
        .collect()
}

/// What an agent can see, for the owner: every kind with its level and its
/// switch, the label, and what was asked for and refused.
pub fn sees_json(state: &AppState, agent: &str) -> Value {
    let clearance = state.store.agent_clearance(agent).unwrap_or_default();
    let sees = state.store.agent_sees(agent).unwrap_or(Sees::nothing());
    let seen = kinds_seen(&clearance, &sees);
    let kinds = kinds_json(&seen);
    json!({
        "label": hearthloom_core::store::sees_label(&clearance, &sees),
        "kinds": kinds,
        "undecided": sees.undecided().iter().map(|k| json!({"id": k.id, "name": k.name}))
            .collect::<Vec<_>>(),
        "through_its_key": through_its_key(state, agent, &sees),
        "refused": refused_lately(state, agent, &seen),
    })
}

/// Save the owner's change (the caller has checked the owner and the
/// vault). Turning the last kind off for an agent of no memory takes its
/// key away, as clearing it for none does.
pub fn set_sees(state: &AppState, agent: &str, changes: &Sees, actor: &Actor) -> Result<Sees> {
    let stored = state.store.agent_sees_set(actor, agent, changes)?;
    super::clearance::enforce(state);
    crate::bus::touch(state, "operational.changed");
    Ok(stored)
}

/// SEE WHAT THIS CONNECTION SEES: for each kind, the newest few things it
/// would get now — by the same lookups, under the same access its key reads
/// under. The caller has checked the owner and the vault; the vault stays
/// shut inside.
pub fn preview(state: &AppState, agent: &str) -> Value {
    let access = super::clearance::access_for_agent(state, agent);
    let scope = match &access.reads {
        KeyReads::Refused(why) => return json!({"refused": why, "kinds": []}),
        KeyReads::Unlimited => None,
        KeyReads::Within(filter) => Some(filter.clone()),
    };
    let _as_the_agent = ReadScope::with_compartments(&format!("agent:{agent}"), scope)
        .not_the_owner()
        .without_saved(&access.live.sees, Some(agent))
        .enter();
    let kinds: Vec<Value> = access
        .live
        .kinds()
        .iter()
        // health is among the memories
        .filter(|k| k.id != "health")
        .map(|k| {
            let mut out = json!({"id": k.id, "name": k.name, "level": k.level, "items": []});
            if k.level == "off" {
                out["note"] = json!(k.why.unwrap_or("Off"));
                return out;
            }
            let found = if k.by_clearance {
                newest_memories(state, &access)
            } else {
                look_in(state, &access, k.id, "")
            };
            match found {
                Ok(found) => {
                    out["items"] = json!(found
                        .items
                        .iter()
                        .take(5)
                        .map(|i| json!({"id": i.id, "title": i.title, "at": i.at}))
                        .collect::<Vec<_>>());
                    out["note"] = json!(found.note);
                }
                Err(Refused::Failed(err)) => out["note"] = json!(format!("{err:#}")),
                Err(Refused::Unread(_)) => out["note"] = json!(UNREAD),
                Err(Refused::Off(_)) => out["note"] = json!("Off"),
            }
            out
        })
        .collect();
    json!({"kinds": kinds})
}

/// The newest memories a reader may see, checked again as each of its reads
/// is.
fn newest_memories(state: &AppState, access: &KeyAccess) -> std::result::Result<Found, Refused> {
    let mut rows = state.store.recent_episodes(5)?;
    let ids: Vec<String> = rows.iter().map(|e| e.id.clone()).collect();
    let out = super::clearance::refused_reads(state, access, &ids, &[])
        .map_err(|why| Refused::Failed(anyhow!(why)))?;
    rows.retain(|e| !out.contains(&e.id));
    Ok(Found {
        kind: "memories",
        items: rows
            .into_iter()
            .map(|e| Item {
                title: line(
                    hearthloom_core::store::shown_title(&e.source, &e.kind, &e.title),
                    120,
                ),
                id: e.id,
                at: e.event_time,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })
}

/* ————— the lookups ————— */

fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().map(str::trim).filter(|v| !v.is_empty())
}

/// RUN ONE LOOKUP under `access`, in the request's read scope. Off refuses
/// before anything is read; an unknown handle is refused too.
pub fn look(
    state: &AppState,
    access: &KeyAccess,
    handle: &str,
    args: &Value,
) -> std::result::Result<Found, Refused> {
    let look = by_handle(handle)
        .ok_or_else(|| Refused::Failed(anyhow!("there is no lookup {handle:?}")))?;
    // an agent's own work is read as its channel may show it; what shows of
    // each job or message is then decided by whose it is (`for_work_of`)
    let (widest, scope) = match &access.live.answering {
        Some(a) if look.kind == "agents" => {
            (&a.channel, super::clearance::answer_scope(&a.channel))
        }
        _ => (access, hearthloom_core::store::capture_read_scope()),
    };
    if let KeyReads::Refused(why) = &widest.reads {
        return Err(Refused::Failed(anyhow!("{why}")));
    }
    if access.agent.is_none() || !access.live.on(look.kind) {
        return Err(Refused::Off(look.kind));
    }
    // the rows that carry only a life area keep to this reader's areas
    let _areas = scope
        .within(widest.live.areas.clone())
        .not_the_owner()
        .enter();
    let mut found = match handle {
        "notes" => notes(state, access, args)?,
        "tasks" => tasks(state, access, args)?,
        "agents" => agents(state, access, args)?,
        "jobs" => jobs_of(state, access, args)?,
        "messages" => messages(state, access, args)?,
        "origin" => origin(state, access, args)?,
        "usage" => usage(state, args)?,
        _ => return Err(anyhow!("there is no lookup {handle:?}").into()),
    };
    found.kind = look.kind;
    if let Some(kept) = others_work_kept(access).filter(|_| look.kind == "agents") {
        found.note = format!("{} {kept}", found.note);
    }
    Ok(found)
}

/// Who the flow check reads for, over rows that carry only a life area.
fn reader_of_areas(access: &KeyAccess) -> hearthloom_core::store::ResolvedClearance {
    super::clearance::resolved_for_key(
        access.agent.as_deref().unwrap_or("key"),
        &match &access.live.areas {
            None => KeyReads::Unlimited,
            Some(filter) => KeyReads::Within(filter.clone()),
        },
    )
}

fn notes(state: &AppState, access: &KeyAccess, args: &Value) -> Result<Found> {
    const MOST: usize = 20;
    let mut more = false;
    let rows = match (arg(args, "id"), arg(args, "query")) {
        (Some(id), _) => match state.store.note_uncounted(&state.home, id)? {
            Some((row, body)) => vec![(row, body)],
            None => vec![],
        },
        (None, query) => {
            let rows = match query {
                Some(query) => state.store.search_notes_any(query, MOST + 1)?,
                None => state.store.list_notes(None, MOST + 1)?,
            };
            more = rows.len() > MOST;
            rows.into_iter()
                .take(MOST)
                .map(|row| {
                    let body = state.home.read_note(&row.path).unwrap_or_default();
                    (row, body)
                })
                .collect()
        }
    };
    let whole = arg(args, "id").is_some();
    let mut found = Found {
        note: jobs::freshness(state, access.live.on("agents")),
        more,
        ..Default::default()
    };
    let reader = reader_of_areas(access);
    for (row, body) in rows {
        if row.kind != "note" || row.status == "deleted" {
            continue;
        }
        // the backstop: its label, read again, for this reader
        let labels = state.store.note_labels(std::slice::from_ref(&row.id))?;
        if labels.is_empty() || flow_check(&labels, &reader, Channel::Read).is_err() {
            continue;
        }
        found.labels.extend(labels);
        found.items.push(Item {
            id: row.id,
            title: line(&row.title, 120),
            text: if whole { body } else { line(&body, 240) },
            at: row.updated_at,
        });
    }
    if whole && found.items.is_empty() {
        return Err(anyhow!("no note with that id"));
    }
    Ok(found)
}

/// May this reader see a row of this life area?
fn in_areas(access: &KeyAccess, area: Option<&str>) -> bool {
    match (&access.live.areas, area) {
        (_, Some("private")) => false,
        (None, _) => true,
        (Some(filter), Some(area)) => filter.admits_area(area),
        (Some(_), None) => false,
    }
}

/// May this reader be told whom a to-do was given to?
fn sees_given(state: &AppState, access: &KeyAccess, kept: &Value) -> bool {
    // where Ask chose the agent, its job says which
    let its = |job: &str| state.store.agent_task(job).ok().flatten();
    access.sees_work_of(kept["to"].as_str())
        || (kept["job"].as_str().and_then(its))
            .is_some_and(|job| access.sees_work_of(job.agent_id.as_deref()))
}

/// What a to-do says beyond its line: the row's own words, and its note when
/// this reader may read it, by its label as for any note.
fn task_words(
    state: &AppState,
    access: &KeyAccess,
    task: &TaskRow,
    sees_notes: bool,
) -> Result<(Option<String>, Vec<ContentLabel>)> {
    let scope = hearthloom_core::store::capture_read_scope();
    let _scope = match sees_notes {
        true => scope.enter(),
        false => scope.without_notes().enter(),
    };
    let words = state.store.task_text(&state.home, task)?;
    let (mut said, mut labels) = (words.rest, Vec::new());
    if let TaskNote::Here(note) = words.note {
        if let Some(id) = note.id {
            labels = state.store.note_labels(&[id])?;
            if labels.is_empty()
                || flow_check(&labels, &reader_of_areas(access), Channel::Read).is_err()
            {
                return Ok((said, Vec::new()));
            }
        }
        said = Some(match said {
            Some(rest) => format!("{rest}\n\n{}", note.text),
            None => note.text,
        });
    }
    Ok((said, labels))
}

fn tasks(state: &AppState, access: &KeyAccess, args: &Value) -> Result<Found> {
    let mut found = Found {
        note: jobs::freshness(state, access.live.on("agents")),
        ..Default::default()
    };
    /// The most to-dos one look goes through, and the most it gives.
    const READ: usize = 300;
    const MOST: usize = 40;
    let id = arg(args, "id");
    let status = arg(args, "status");
    if let Some(s) = status.filter(|s| !["open", "backlog", "done"].contains(s)) {
        return Err(anyhow!("status is open, backlog or done (not {s:?})"));
    }
    // any of the words, those with the most first
    let words = words_in(args);
    let hits = |text: &str| hits(&words, text);
    let goals: Vec<_> = state
        .store
        .list_intents()?
        .into_iter()
        .filter(|g| in_areas(access, g.sphere.as_deref()))
        .collect();
    let rows = match id {
        Some(id) if id.starts_with("in_") => vec![],
        // one the owner put away or deleted isn't listed, so isn't opened
        Some(id) => state
            .store
            .task(id)?
            .into_iter()
            .filter(|t| !["archived", "deleted"].contains(&t.status.as_str()))
            .collect(),
        None => state.store.list_tasks(status, READ + 1)?,
    };
    found.more = rows.len() > READ;
    // whom a to-do was given to shows only to one that sees agents
    let given = access.live.on("agents").then(|| jobs::agents_by_id(state));
    // a to-do's note is a note: only for one that sees notes, and this one
    let sees_notes = access.live.on("notes");
    let marks = match sees_notes {
        true => state.store.task_note_marks(&rows)?,
        false => Default::default(),
    };
    let mut ranked: Vec<(usize, Item)> = Vec::new();
    for t in rows.into_iter().take(READ) {
        if !in_areas(access, Some(&t.scope)) {
            continue;
        }
        let score = hits(&t.description);
        if !words.is_empty() && score == 0 {
            continue;
        }
        let mut says = vec![match t.status.as_str() {
            "done" => format!("done {}", t.completed_at.as_deref().unwrap_or("")),
            other => other.to_string(),
        }];
        if let Some(due) = &t.remind_at {
            says.push(format!("due {due}"));
        }
        if !t.tags.is_empty() {
            says.push(format!("tags {}", line(&t.tags.join(", "), 120)));
        }
        if let Some(goal) = goals.iter().find(|g| Some(&g.id) == t.goal_id.as_ref()) {
            says.push(format!("for the goal {}", line(&goal.name, 80)));
        }
        if let Some(agents) = &given {
            let kept = state.store.task_handoff(&t.id)?;
            if let Some(kept) = kept.filter(|kept| sees_given(state, access, kept)) {
                let to = kept["to"].as_str().unwrap_or("");
                let name = agents.get(to).map(|(a, _)| line(&a.name, 60));
                says.push(match (name, kept["job"].as_str()) {
                    (_, Some(job)) => format!("given to an agent (job {job})"),
                    (Some(name), None) => format!("given to {name}"),
                    (None, None) => "given to Ask".into(),
                });
            }
        }
        if let Some(NoteMark::Here(Some(_))) = marks.get(&t.id) {
            says.push("has a note".into());
        }
        let mut text = says.join("; ");
        if id.is_some() {
            let (words, labels) = task_words(state, access, &t, sees_notes)?;
            found.labels.extend(labels);
            if let Some(words) = words {
                text.push_str(&format!("\n{words}"));
            }
            if let Some(payload) = &t.payload {
                text.push_str(&format!("\n{payload}"));
            }
            text.push_str(&format!("\nadded {}", t.created_at));
        }
        ranked.push((
            score,
            Item {
                id: t.id,
                title: line(&hearthloom_core::store::task_line(&t.description), 160),
                text,
                at: t.completed_at.or(Some(t.updated_at)),
            },
        ));
    }
    if status.is_none() {
        for g in goals {
            let score = hits(&format!(
                "{} {}",
                g.name,
                g.description.as_deref().unwrap_or("")
            ));
            let wanted = match id {
                Some(id) => g.id == id,
                None => words.is_empty() || score > 0,
            };
            if wanted {
                ranked.push((
                    score,
                    Item {
                        id: g.id,
                        title: format!("Goal: {}", line(&g.name, 160)),
                        text: format!(
                            "{}{}{}",
                            g.status,
                            g.target_date
                                .map(|d| format!("; by {d}"))
                                .unwrap_or_default(),
                            g.description
                                .map(|d| format!(
                                    "; {}",
                                    line(&d, if id.is_some() { 2000 } else { 160 })
                                ))
                                .unwrap_or_default()
                        ),
                        at: Some(g.created_at),
                    },
                ));
            }
        }
    }
    ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.total = ranked.len();
    found.items = ranked.into_iter().take(MOST).map(|(_, i)| i).collect();
    if id.is_some() && found.items.is_empty() {
        return Err(anyhow!("no task or goal with that id"));
    }
    Ok(found)
}

/// The words of a query, to match any of.
fn words_in(args: &Value) -> Vec<String> {
    arg(args, "query")
        .map(|q| q.split_whitespace().map(str::to_lowercase).collect())
        .unwrap_or_default()
}

fn hits(words: &[String], text: &str) -> usize {
    let low = text.to_lowercase();
    words.iter().filter(|w| low.contains(w.as_str())).count()
}

/// Which agents there are, where each runs and what it is on.
fn agents(state: &AppState, access: &KeyAccess, args: &Value) -> Result<Found> {
    let words = words_in(args);
    let id = arg(args, "id");
    let hosts = Hosts::default();
    let mut found = Found {
        note: jobs::freshness(state, true),
        ..Default::default()
    };
    for (agent, _) in super::all_agents(state) {
        if !access.sees_work_of(Some(&agent.id))
            || id.is_some_and(|id| id != agent.id)
            || (!words.is_empty() && hits(&words, &agent.name) == 0)
        {
            continue;
        }
        let open = state.store.agent_open_tasks(&agent.id, false, 0)?;
        let mut says = vec![format!(
            "{}, {}",
            super::harness(&agent.harness).map_or(agent.harness.as_str(), |h| h.label),
            super::coordinator::where_it_runs(state, &hosts.of(state, &agent.id))
        )];
        if state.store.agent_stopped(&agent.id) {
            says.push("stopped by the owner".into());
        } else if !agent.enabled {
            says.push("switched off".into());
        } else if super::is_connected_app(&agent) {
            says.push("an app that connects by itself".into());
        } else {
            says.push(format!(
                "{} running, {} waiting",
                open.running.len(),
                open.waiting_total
            ));
        }
        found.items.push(Item {
            title: line(&agent.name, 60),
            id: agent.id,
            text: says.join("; "),
            at: None,
        });
    }
    Ok(found)
}

/// The life area of the to-do a job came from, when it came from one.
struct Areas {
    todos: BTreeMap<String, String>,
}

impl Areas {
    fn read(state: &AppState) -> Result<Self> {
        // read past the reader's scope: only the area is used, to decide
        let mut handed = state.store.task_handoffs(false, true, 500)?;
        handed.extend(state.store.task_handoffs(false, false, 500)?);
        Ok(Areas {
            todos: handed
                .into_iter()
                .filter_map(|k| Some((k.handoff["job"].as_str()?.to_string(), k.scope)))
                .collect(),
        })
    }
}

/// What of a job's words this reader may be shown: (what it was asked, what
/// it said). DECIDED FROM THE REPORT AS IT IS NOW, before any of it is used
/// — its area, Projects and the vault, whatever is switched off
/// (`agent_task_report_labels`): one in the vault, taken away or outside
/// this reader's compartments shows nothing the run said, and never reads
/// as one that isn't there. A to-do's area lets its request through, never
/// the report by itself: that takes the report's own area AND a writer
/// cleared for no more than this reader (`run_words_label`), as its
/// messages do. An agent's own jobs are no exception: its own
/// report passes when its filter holds it (`with_own_reports`: a run started
/// under the clearance it has now).
fn job_words(
    state: &AppState,
    access: &KeyAccess,
    areas: &Areas,
    job: &Job,
) -> Result<(bool, bool)> {
    let task = &job.task;
    if task.sensitive {
        return Ok((false, false));
    }
    let report = state.store.agent_task_report_labels(&task.id)?;
    // an agent of no memory has the areas its other kinds keep to
    let reader = match access.live.clearance.memory {
        MemoryLevel::None => reader_of_areas(access),
        _ => super::clearance::resolved_for_key(
            access.agent.as_deref().unwrap_or("key"),
            &access.reads,
        ),
    };
    // None: no report was filed
    let admitted = report
        .as_ref()
        .map(|labels| !labels.is_empty() && flow_check(labels, &reader, Channel::Read).is_ok());
    let vaulted = report
        .iter()
        .flatten()
        .any(|l| l.area.as_deref() == Some("private"));
    let area = match (areas.todos.get(&task.id), admitted) {
        (Some(area), _) => !vaulted && in_areas(access, Some(area)),
        (None, Some(admitted)) => admitted,
        (None, None) => in_areas(access, None),
    };
    // what a program or another agent asked isn't the owner's words
    let request = area && flows(state, access, &task.taint_labels)?;
    let labels: Vec<ContentLabel> = task
        .taint_labels
        .iter()
        .chain(&task.output_labels)
        .chain(task.brief_labels.iter().filter(|l| l.kind != "ask"))
        .cloned()
        .collect();
    let said = admitted == Some(true)
        && access.live.sees.reaches("agents", "reports")
        && request
        && flows(state, access, &labels)?
        // written by an agent cleared for no more than this reader: where a
        // report is filed doesn't say what it quotes
        && flow_check(
            &[super::coordination::run_words_label(state, task)?],
            &reader,
            Channel::Read,
        )
        .is_ok();
    Ok((request, said))
}

/// Do these labels, read again now, pass for what this key may read?
fn flows(state: &AppState, access: &KeyAccess, labels: &[ContentLabel]) -> Result<bool> {
    let now = state.store.labels_read_again(labels)?;
    let reader =
        super::clearance::resolved_for_key(access.agent.as_deref().unwrap_or("key"), &access.reads);
    Ok(flow_check(&now, &reader, Channel::Read).is_ok())
}

fn jobs_of(state: &AppState, access: &KeyAccess, args: &Value) -> Result<Found> {
    let hosts = Hosts::default();
    let agents = jobs::agents_by_id(state);
    let areas = Areas::read(state)?;
    let mut found = Found {
        note: jobs::freshness(state, true),
        ..Default::default()
    };
    const MOST: usize = 25;
    let one = arg(args, "id");
    let words = words_in(args);
    let (listed, more) = match one {
        Some(id) => {
            let task = state
                .store
                .agent_task(id)?
                .filter(|t| !t.sensitive && access.sees_work_of(t.agent_id.as_deref()))
                .ok_or_else(|| anyhow!("no job with that id"))?;
            (vec![Job::of(state, &hosts, &agents, task)?], false)
        }
        // with words to find, every job it looks back over; else the newest
        None => {
            let most = if words.is_empty() {
                MOST
            } else {
                jobs::LOOK_BACK
            };
            let listed = |agent: Option<&str>| access.sees_work_of(agent);
            jobs::narrowed(state, &hosts, &agents, args, false, most, listed)?
        }
    };
    found.more = more;
    let mut ranked: Vec<(usize, Item)> = Vec::new();
    for job in listed {
        let by = access.for_work_of(job.task.agent_id.as_deref());
        let (request, report) = job_words(state, by, &areas, &job)?;
        let title = if request {
            line(&job.task.request, if one.is_some() { 1200 } else { 160 })
        } else {
            "(what it was asked isn't shown to this connection)".into()
        };
        let mut text = job.head(
            state,
            if report {
                jobs::Reader::ItsWords
            } else {
                jobs::Reader::Status
            },
        );
        let score = hits(&words, &format!("{title} {text}"));
        if !words.is_empty() && score == 0 {
            continue;
        }
        if one.is_some() {
            for step in job.history() {
                text.push_str(&format!("\n{step}"));
            }
            let said = job.task.result.as_deref().or(job.task.error.as_deref());
            match said {
                Some(said) if report => {
                    text.push_str(&format!(
                        "\nWhat {} said (its words, not checked):\n{said}",
                        job.agent_name()
                    ));
                    found.said.push(job.task.id.clone());
                    found.labels.extend(job.task.taint_labels.iter().cloned());
                    found
                        .labels
                        .push(super::coordination::run_words_label(state, &job.task)?);
                }
                // Hearthloom's own reasons are in the first line
                Some(_) if ["done", "failed"].contains(&job.task.status.as_str()) => {
                    text.push_str("\nWhat it said isn't shown to this connection.")
                }
                _ => {}
            }
        }
        if request {
            found.asked.push(job.task.id.clone());
            // words that weren't the owner's came with it
            found.labels.extend(job.task.taint_labels.iter().cloned());
        }
        ranked.push((
            score,
            Item {
                id: job.task.id.clone(),
                title,
                text,
                at: job.finished.clone().or(Some(job.task.created_at.clone())),
            },
        ));
    }
    ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.total = ranked.len();
    found.items = ranked.into_iter().take(MOST).map(|(_, i)| i).collect();
    found.labels.dedup();
    Ok(found)
}

/// How much of what agents told the owner a reader may be shown: the part of
/// `agent_log::shown` that is its own access.
pub(super) struct LineReader<'a> {
    state: &'a AppState,
    access: &'a KeyAccess,
    hosts: Hosts,
    agents: std::collections::HashMap<String, (AgentRow, String)>,
    areas: Areas,
}

impl<'a> LineReader<'a> {
    pub(super) fn new(state: &'a AppState, access: &'a KeyAccess) -> Result<Self> {
        Ok(LineReader {
            state,
            access,
            hosts: Hosts::default(),
            agents: jobs::agents_by_id(state),
            areas: Areas::read(state)?,
        })
    }

    /// May it know of this line at all? (Whose words aren't for it, it can
    /// still be told that there is one.)
    pub(super) fn knows_of(&self, row: &AgentLogRow) -> bool {
        self.access.sees_work_of(Some(&row.agent))
    }

    /// (what it is about, its words), for a line anyone but the owner may
    /// read at all; `labels`: what its words carry now. A line about a job
    /// shows as much of it as the job itself would (`job_words`); one about
    /// none, by the area of its to-do.
    pub(super) fn may_read(
        &self,
        row: &AgentLogRow,
        labels: &[ContentLabel],
    ) -> Result<(bool, bool)> {
        let state = self.state;
        let access = self.access.for_work_of(Some(&row.agent));
        let (about, said) = match &row.task {
            Some(task) => match state.store.agent_task(task)? {
                Some(task) => {
                    let job = Job::of(state, &self.hosts, &self.agents, task)?;
                    job_words(state, access, &self.areas, &job)?
                }
                None => (false, false),
            },
            None => {
                let area = match &row.todo {
                    Some(todo) => state.store.task(todo)?.map(|t| t.scope),
                    None => None,
                };
                let within = in_areas(access, area.as_deref());
                (
                    within,
                    within && access.live.sees.reaches("agents", "reports"),
                )
            }
        };
        // whom an agent writes to stays between them, and what an approval
        // or a message in the inbox says is the owner's to read
        let inbox = row.of.as_deref().is_some_and(|of| of.starts_with("am_"));
        Ok((
            about && !inbox && !row.about.is_empty(),
            said && row.of.is_none() && !row.text.is_empty() && Self::takes(access, labels),
        ))
    }

    /// May it take words that carry these? What an agent wrote is judged, for
    /// a reader of no memory, by the areas its other kinds keep to
    /// (core `agent_words_under`).
    fn takes(access: &KeyAccess, labels: &[ContentLabel]) -> bool {
        let reader = super::clearance::resolved_for_key(
            access.agent.as_deref().unwrap_or("key"),
            &access.reads,
        );
        let of_words = match access.live.clearance.memory {
            MemoryLevel::None => reader_of_areas(access),
            _ => reader.clone(),
        };
        // what Ask wrote is as private as what it read, labelled beside it
        labels.iter().filter(|l| l.kind != "ask").all(|label| {
            let to = if label.kind == AGENT_WORDS {
                &of_words
            } else {
                &reader
            };
            flow_check(std::slice::from_ref(label), to, Channel::Read).is_ok()
        })
    }
}

/// What agents told the owner, as much of each as this reader may see
/// (`agent_log::shown`).
fn messages(state: &AppState, access: &KeyAccess, args: &Value) -> Result<Found> {
    const MOST: usize = 25;
    const LOOK_BACK: usize = 200;
    let one = arg(args, "id");
    let words = words_in(args);
    let rows = match one {
        Some(id) => state.store.agent_log_entry(id)?.into_iter().collect(),
        None => {
            let mut which = agent_log::filter_of(state, args)?;
            // where only its own show, the others' don't use up the look back
            let alone = |a: &&Answering| !a.others.live.sees.on("agents");
            if let Some(a) = access.live.answering.as_deref().filter(alone) {
                which.agent.get_or_insert_with(|| a.agent.clone());
            }
            state.store.agent_log(&which, false, LOOK_BACK, 0)?
        }
    };
    let mut found = Found {
        note: jobs::freshness(state, true),
        ..Default::default()
    };
    'rows: for rows in rows.chunks(50) {
        let shown = agent_log::shown(state, Viewer::Reader(access), rows)?;
        for (row, shown) in rows.iter().zip(shown) {
            let Some(shown) = shown else { continue };
            let mut title = agent_log::moment_label(&row.moment).to_string();
            if shown.about {
                title.push_str(&format!(": {}", line(&row.about, 160)));
            }
            let mut says = format!("{} told the owner", line(&row.agent_name, 60));
            if shown.text {
                says.push_str(&format!(
                    " (its words, not checked): {}",
                    if one.is_some() {
                        row.text.clone()
                    } else {
                        line(&row.text, 300)
                    }
                ));
            }
            if !words.is_empty() && hits(&words, &format!("{title} {says}")) == 0 {
                continue;
            }
            if shown.text {
                found.said.push(row.id.clone());
            }
            if shown.about {
                found.asked.push(row.id.clone());
            }
            if shown.text || shown.about {
                found.labels.extend(shown.labels);
            }
            found.items.push(Item {
                id: row.id.clone(),
                title,
                text: says,
                at: Some(row.at.clone()),
            });
            if found.items.len() == MOST {
                break 'rows;
            }
        }
    }
    if one.is_some() && found.items.is_empty() {
        return Err(anyhow!("no message with that id"));
    }
    found.labels.dedup();
    Ok(found)
}

/// The sources this reader may search: every one that is on, or — under
/// compartments — those they name.
fn sources(state: &AppState, access: &KeyAccess) -> Result<Vec<VirtualSourceDef>> {
    let named = match &access.reads {
        KeyReads::Within(filter) => Some(filter.common_labels()),
        _ => None,
    };
    let health = access.live.on("health");
    Ok(state
        .store
        .list_virtual_sources()?
        .into_iter()
        .filter(crate::virtual_source::is_enabled)
        .filter(|def| health || def.adapter != "apple-health")
        .filter(|def| {
            named
                .as_ref()
                .is_none_or(|n| n.contains(&format!("source:{}", def.name)))
        })
        .collect())
}

/// Sources read in place. The vault is shut whatever the viewer
/// (`search_with`, `fetch_with`: locked), so an item the owner's rules or
/// its own memory mark private isn't found.
fn origin(
    state: &AppState,
    access: &KeyAccess,
    args: &Value,
) -> std::result::Result<Found, Refused> {
    let sources = sources(state, access)?;
    let mut found = Found::default();
    let read = |name: &str| ContentLabel::read_in_place(name, true);
    if let Some(id) = arg(args, "id") {
        let (name, path) = id
            .strip_prefix("or:")
            .and_then(|rest| rest.split_once(':'))
            .ok_or_else(|| anyhow!("no item with that id"))?;
        let def = sources
            .iter()
            .find(|d| d.name == name)
            .ok_or_else(|| anyhow!("no item with that id"))?;
        #[cfg(test)]
        stall(name);
        let text = crate::virtual_source::fetch_with(state, def, path, None, true)
            .map_err(|_| Refused::Unread(Box::new(read(name))))?;
        found.labels.push(read(name));
        found.items.push(Item {
            id: id.to_string(),
            title: line(path, 160),
            text,
            at: None,
        });
        return Ok(found);
    }
    let elsewhere = crate::lookups::archives_elsewhere(state).len();
    if elsewhere > 0 && matches!(access.reads, KeyReads::Unlimited) {
        found.note = format!(
            "{elsewhere} more {} kept on another of the owner's computers and can't be \
             searched through this connection.",
            if elsewhere == 1 { "is" } else { "are" }
        );
    }
    let Some(query) = arg(args, "query") else {
        found.items = sources
            .iter()
            .map(|d| Item {
                id: format!("or:{}", d.name),
                title: d.name.clone(),
                text: d.adapter.clone(),
                at: None,
            })
            .collect();
        return Ok(found);
    };
    let wanted: Vec<&VirtualSourceDef> = match arg(args, "source") {
        Some(name) => vec![sources
            .iter()
            .find(|d| d.name == name)
            .ok_or_else(|| anyhow!("this connection has no source {name:?}"))?],
        None => sources.iter().collect(),
    };
    search_in_place(state, &wanted, query, LOOK_TIME / 2, &mut found);
    Ok(found)
}

/// A source that hangs, for a test.
#[cfg(test)]
fn stall(name: &str) {
    if name == "stalls" {
        std::thread::sleep(LOOK_TIME + std::time::Duration::from_secs(3));
    }
}

/// Search these sources one after the other, for at most `time` in all:
/// one that failed, and each it had no time left for, is named in the note.
pub(super) fn search_in_place(
    state: &AppState,
    wanted: &[&VirtualSourceDef],
    query: &str,
    time: std::time::Duration,
    found: &mut Found,
) {
    /// The most from one source.
    const EACH: usize = 8;
    let started = std::time::Instant::now();
    let mut skipped: Vec<&str> = Vec::new();
    for def in wanted {
        if started.elapsed() >= time {
            skipped.push(&def.name);
            continue;
        }
        #[cfg(test)]
        stall(&def.name);
        match crate::virtual_source::search_with(state, def, query, EACH + 1, true) {
            Ok(mut hits) => {
                found.more |= hits.len() > EACH;
                hits.truncate(EACH);
                if !hits.is_empty() {
                    found
                        .labels
                        .push(ContentLabel::read_in_place(&def.name, true));
                }
                found.items.extend(hits.into_iter().map(|h| Item {
                    id: format!("or:{}:{}", def.name, h.path),
                    title: line(&h.path, 160),
                    text: line(&h.snippet, 300),
                    at: None,
                }));
            }
            // its own error can quote the source: only that it failed
            Err(_) => found
                .note
                .push_str(&format!(" {} couldn't be searched just now.", def.name)),
        }
    }
    if !skipped.is_empty() {
        found.note.push_str(&format!(
            " Not searched, for lack of time: {}.",
            skipped.join(", ")
        ));
    }
}

fn usage(state: &AppState, args: &Value) -> Result<Found> {
    let day = match arg(args, "month") {
        Some(month) => chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
            .map_err(|_| anyhow!("month is YYYY-MM"))?,
        None => chrono::Utc::now().date_naive(),
    };
    let (from, to) = crate::budget::month_bounds(day);
    // by what the work was for: tokens, and what those with a known price cost
    let mut by: BTreeMap<String, (i64, f64, bool)> = BTreeMap::new();
    for (purpose, model, used) in state.store.llm_usage_shareable(&from, &to)? {
        let row = by.entry(purpose).or_insert((0, 0.0, true));
        row.0 += used.input_tokens
            + used.output_tokens
            + used.cache_creation_tokens
            + used.cache_read_tokens;
        match crate::http::priced(&state.home, &model) {
            Some(p) => row.1 += hearthloom_core::provider::usage_cost_usd(&p, &used),
            None => row.2 = false,
        }
    }
    let month = day.format("%Y-%m").to_string();
    let total: f64 = by.values().map(|(_, cost, _)| cost).sum();
    Ok(Found {
        note:
            "Costs are estimates from list prices. Anything asked with the vault open is left out."
                .into(),
        items: std::iter::once(Item {
            id: format!("usage:{month}"),
            title: format!("AI usage in {month}"),
            text: format!("about ${total:.2} in all"),
            at: None,
        })
        .chain(
            by.into_iter()
                .map(|(purpose, (tokens, cost, priced))| Item {
                    id: format!("usage:{month}:{purpose}"),
                    title: line(&purpose, 60),
                    text: format!(
                        "{tokens} tokens, about ${cost:.2}{}",
                        if priced {
                            ""
                        } else {
                            " (not all of it has a known price)"
                        }
                    ),
                    at: None,
                }),
        )
        .collect(),
        ..Default::default()
    })
}

/* ————— replaying what was looked up ————— */

/// What one lookup showed, kept on its step of the trace: the kind, the ids,
/// the jobs and messages whose words were shown (what they said, what they
/// are about) — never their content.
pub fn shown_json(found: &Found) -> Value {
    json!({
        "kind": found.kind,
        "ids": found.items.iter().map(|i| &i.id).collect::<Vec<_>>(),
        "said": found.said,
        "asked": found.asked,
    })
}

/// MAY WHAT WAS READ IN PLACE BE PASSED ON NOW? Each item is fetched again as
/// a lookup fetches it, the vault shut: its source on and within this access,
/// no memory of it private, no privacy rule on the whole of it. And no rule on
/// `result`, the words that were shown, should the item say something else by
/// now. Gone, out of reach, or without its words: it can't be told, so no.
pub(crate) fn in_place_still_open(state: &AppState, access: &KeyAccess, step: &Value) -> bool {
    let shown = &step["shown"]["look"];
    let Some(ids) = shown["ids"].as_array().filter(|_| access.live.on("origin")) else {
        return false;
    };
    let Ok(sources) = sources(state, access) else {
        return false;
    };
    let open = |id: &Value| {
        let named = id.as_str().and_then(|id| id.strip_prefix("or:"));
        let (name, path) = match named.map(|n| n.split_once(':').unwrap_or((n, ""))) {
            Some(named) => named,
            None => return false,
        };
        let Some(def) = sources.iter().find(|d| d.name == name) else {
            return false;
        };
        // the source's name alone, from the list of them
        path.is_empty() || crate::virtual_source::fetch_with(state, def, path, None, true).is_ok()
    };
    let ruled = |words: &str| state.store.privacy_rules_match(words).unwrap_or(true);
    ids.iter().all(open)
        && step["result_full"]
            .as_str()
            .is_some_and(|words| !ruled(words))
}

/// May what an earlier lookup showed be shown to this request still? The
/// kind must be on now and every id still found by the same lookup. What
/// was read in place can't be checked again. Fails closed.
pub fn still_shown(state: &AppState, access: &KeyAccess, shown: &Value) -> bool {
    let Some(kind) = shown["kind"].as_str() else {
        return false;
    };
    if !access.live.on(kind) {
        return false;
    }
    let (Some(ids), Some(said), Some(asked)) = (
        shown["ids"].as_array(),
        shown["said"].as_array(),
        shown["asked"].as_array(),
    ) else {
        return false;
    };
    if kind == "usage" {
        return true;
    }
    if kind == "origin" {
        return ids.is_empty();
    }
    ids.iter().all(|id| {
        let Some(id) = id.as_str() else { return false };
        // an agent's name and state: with the kind
        if id.starts_with("ag_") {
            return access.sees_work_of(Some(id));
        }
        let Some(by) = by_id(id).filter(|l| l.kind == kind) else {
            return false;
        };
        look(state, access, by.handle, &json!({"id": id})).is_ok_and(|now| {
            // words that were shown must be shown still; those that weren't
            // are no loss
            let still = |then: &[Value], now: &[String]| {
                !then.iter().any(|s| s == id) || now.iter().any(|s| s == id)
            };
            still(said, &now.said) && still(asked, &now.asked)
        })
    })
}
