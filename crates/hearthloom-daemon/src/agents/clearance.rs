//! Agent clearance in the daemon (v74; core `store/clearance.rs` holds the
//! clearance, the content labels and THE FLOW CHECK). Here is every place
//! content moves toward an agent, and each calls the one check:
//!
//! - the agent's KEY: the middleware enters the agent's clearance as the
//!   request's compartment filter (`key_access`, resolved once per
//!   request) — `none` refuses the key outright, and no key is minted for
//!   such an agent; MCP checks every read result again under the same
//!   access (`check_read`), a backstop for a guard a read path might lack;
//! - BRIEFS: when Ask hands work to an agent, everything the ask read is
//!   labelled and checked against that agent's clearance (`brief_for`);
//!   a brief that drew on more than the agent may see is replaced by the
//!   owner's own words (plus, for an agent with memory, references to the
//!   memories it may read), and the task card says so;
//! - later phases: messages between agents and board entries go through
//!   the same `flow_check` (`Channel::Message`, `Channel::Board`).
//!
//! The vault never reaches an agent, at any level.

use anyhow::Result;
use hearthloom_core::store::{
    flow_check, ApiKeyClaims, Channel, Clearance, CompartmentFilter, ContentLabel, MemoryLevel,
    MessagingChannel, ReadAccess, ReadScope, ResolvedClearance, GIVEN_NOTE, MAX_BRIEF_LABELS,
    OWNER_WORDS,
};
use serde_json::{json, Value};

use super::given_note;
use super::looks::{areas_of, Answering, Live};
use crate::AppState;
use hearthloom_core::store::{Actor, AgentRow, AgentTaskRow, Sees};

/// What a scoped key reads under.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyReads {
    /// No compartment limit (the vault still applies).
    Unlimited,
    /// What the filter admits.
    Within(CompartmentFilter),
    /// Nothing: the request is refused.
    Refused(String),
}

/// What one request by a scoped key reads under: the agent the key belongs
/// to (None = no agent's) and the access resolved for it. The middleware
/// resolves it ONCE per request (`key_access`) and keeps it in the
/// request's extensions, so the MCP backstop checks a read against the
/// same access its SQL filter used, without resolving it again.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyAccess {
    pub agent: Option<String>,
    pub reads: KeyReads,
    /// What the agent sees beside its memories (`looks.rs`); nothing for a
    /// key that is no agent's.
    pub live: Live,
}

/// The agent a key belongs to: its grants name it, or an agent configured
/// here reads with it (a key minted before keys named their agent — one
/// indexed lookup, never a load of every agent).
fn agent_of_key(state: &AppState, claims: &ApiKeyClaims) -> Result<Option<String>> {
    let Some(grants) = &claims.grants else {
        return Ok(None);
    };
    if let Some(agent) = &grants.agent {
        return Ok(Some(agent.clone()));
    }
    state.store.agent_holding_key(&claims.id)
}

/// What a scoped key's request reads under. An agent's key reads under
/// the agent's CURRENT clearance — set here or synced from another node. An
/// agent with none stored reads nothing (v77: the default is none — a new
/// agent has it stored, and the agents this node hosted when it upgraded
/// had theirs kept, so only an agent an older node moved here without one
/// gets here; its key is refused, never revoked). A key that carries a
/// limit of its own (minted before clearances, or before a key couldn't
/// carry both) never reads past it: it reads what both admit. A key whose
/// agent doesn't live here, or whose agent or clearance can't be read,
/// reads nothing (fail closed).
pub fn key_access(state: &AppState, claims: &ApiKeyClaims) -> KeyAccess {
    let refused = |agent: Option<String>, why: &str| KeyAccess {
        agent,
        reads: KeyReads::Refused(why.into()),
        live: Live::default(),
    };
    let Some(grants) = &claims.grants else {
        return KeyAccess {
            agent: None,
            reads: KeyReads::Unlimited,
            live: Live::default(),
        };
    };
    // the key's own limit; one that can't be resolved admits nothing, of any
    // kind: what an agent sees beside its memories isn't held by the filter
    let own_filter = match grants
        .compartment_labels()
        .map(|labels| state.store.compartment_filter(&labels))
        .transpose()
    {
        Ok(filter) => filter,
        Err(_) => return refused(None, "what this key is limited to couldn't be read"),
    };
    let own = |agent: Option<String>| KeyAccess {
        agent,
        reads: match &own_filter {
            None => KeyReads::Unlimited,
            Some(filter) => KeyReads::Within(filter.clone()),
        },
        live: Live::default(),
    };
    let agent_id = match agent_of_key(state, claims) {
        Ok(Some(agent_id)) => agent_id,
        Ok(None) => return own(None),
        Err(_) => return refused(None, "this key's agent couldn't be looked up"),
    };
    agent_access(state, agent_id, own_filter)
}

/// What an agent living here reads under, through a key with no limit of
/// its own: the owner's preview of it (`looks::preview`).
pub(super) fn access_for_agent(state: &AppState, agent_id: &str) -> KeyAccess {
    agent_access(state, agent_id.to_string(), None)
}

/// What a messaging channel is shown, by the clearance the owner gave it: the
/// agents' reports within it, and no other kind of data. Cleared for nothing,
/// or by one that can't be resolved, nothing passes.
pub(crate) fn access_for_channel(state: &AppState, id: &str, clearance: &Clearance) -> KeyAccess {
    let nothing = || KeyReads::Within(CompartmentFilter::default());
    let (reads, reports) = match clearance.memory {
        MemoryLevel::None => (nothing(), false),
        MemoryLevel::All => (KeyReads::Unlimited, true),
        MemoryLevel::Compartments => {
            match state.store.compartment_filter(&clearance.compartments) {
                Ok(filter) => (KeyReads::Within(filter), true),
                Err(_) => (nothing(), false),
            }
        }
    };
    let sees = match reports {
        true => Sees::check(&serde_json::json!({"agents": "reports"})).unwrap_or(Sees::nothing()),
        false => Sees::nothing(),
    };
    let areas = match &reads {
        KeyReads::Within(filter) => Some(filter.clone()),
        _ => None,
    };
    KeyAccess {
        agent: Some(channel_named(id)),
        reads,
        live: Live {
            sees,
            clearance: clearance.clone(),
            areas,
            answering: None,
        },
    }
}

/// The name a messaging channel reads under, as an agent's id is an agent's.
pub(super) const CHANNEL: &str = "channel:";

pub(crate) fn channel_named(id: &str) -> String {
    format!("{CHANNEL}{id}")
}

/// The channel this access is, when it is one's.
pub(crate) fn channel_of(access: &KeyAccess) -> Option<&str> {
    access.agent.as_deref()?.strip_prefix(CHANNEL)
}

/// What an answer to the owner in a messaging channel reads under: what the
/// channel is cleared for, and beside the memories the kinds of data turned
/// on for it. Where the channel's own access shows nothing beside them (it is
/// cleared for nothing, or what for can't be told), neither does this.
pub(crate) fn access_for_answers(state: &AppState, c: &MessagingChannel) -> KeyAccess {
    let mut access = access_for_channel(state, &c.id, &c.clearance);
    if access.live.sees.any() {
        access.live.sees = c.sees();
    }
    access
}

/// WHAT AN AGENT READS TO ANSWER THE OWNER IN ITS OWN CHANNEL: what the
/// channel may show AND what the agent may read, the narrower of the two for
/// every kind. Of the agent, what every node holds of it, since it may live on
/// another; what of that can't be read, or is stopped, reads nothing. The
/// asker stays the channel.
///
/// ONE EXCEPTION, `looks::Answering`: its own jobs and messages go by what the
/// channel may show alone.
pub(crate) fn answers_as(state: &AppState, c: &MessagingChannel, agent: &str) -> KeyAccess {
    let channel = access_for_answers(state, c);
    let (store, nothing) = (&state.store, CompartmentFilter::default());
    let held = match (store.resolve_clearance(agent), store.agent_sees(agent)) {
        (Ok(resolved), Ok(sees)) if !store.agent_stopped(agent) => Some((resolved, sees)),
        _ => None,
    };
    let (clearance, its, sees) = match held {
        Some((resolved, sees)) => {
            let its = match resolved.read_access() {
                ReadAccess::Everything => KeyReads::Unlimited,
                ReadAccess::Within(filter) => KeyReads::Within(filter),
                ReadAccess::Nothing => KeyReads::Within(nothing),
            };
            (resolved.clearance, its, sees)
        }
        None => (
            Clearance::nothing(),
            KeyReads::Within(nothing),
            Sees::nothing(),
        ),
    };
    let both = |a: Option<CompartmentFilter>, b: Option<CompartmentFilter>| match (a, b) {
        (Some(a), Some(b)) => Some(a.and(b)),
        (one, other) => one.or(other),
    };
    let filter_of = |reads: &KeyReads| match reads {
        KeyReads::Unlimited => None,
        KeyReads::Within(filter) => Some(filter.clone()),
        KeyReads::Refused(_) => Some(CompartmentFilter::default()),
    };
    let areas = both(channel.live.areas.clone(), areas_of(&clearance, &its));
    let reads = match both(filter_of(&channel.reads), filter_of(&its)) {
        None => KeyReads::Unlimited,
        Some(filter) => KeyReads::Within(filter),
    };
    let others = KeyAccess {
        agent: channel.agent.clone(),
        reads,
        live: Live {
            sees: channel.live.sees.and(&sees),
            clearance: narrower(&channel.live.clearance, &clearance),
            areas,
            answering: None,
        },
    };
    let mut access = others.clone();
    // on wherever its own may show: whose each job is decides what of it does
    access.live.sees = (access.live.sees).with_kind_of("agents", &channel.live.sees);
    access.live.answering = Some(Box::new(Answering {
        agent: agent.to_string(),
        channel,
        others,
    }));
    access
}

/// WHOSE SWITCHES HIDE SAVED COPIES from this reader, and whose own reports
/// stay among them. An agent in its own channel keeps its own while the
/// channel shows reports.
fn saved_by(access: &KeyAccess) -> (&Sees, Option<&str>) {
    let Some(a) = &access.live.answering else {
        return (&access.live.sees, access.agent.as_deref());
    };
    let channel = &a.channel.live.sees;
    let shown = !channel.decided("agents") || channel.reaches("agents", "reports");
    (&a.others.live.sees, shown.then_some(a.agent.as_str()))
}

/// Of two clearances, what both name. FOR WORDS ONLY (`Live::kinds`): what may
/// be read is the two filters' to say, which can also meet in what neither
/// names alike (an area, and a project in it).
fn narrower(one: &Clearance, other: &Clearance) -> Clearance {
    let level = |c: &Clearance| match c.memory {
        MemoryLevel::None => 0,
        MemoryLevel::Compartments => 1,
        MemoryLevel::All => 2,
    };
    let less = if level(one) <= level(other) {
        one
    } else {
        other
    };
    let mut both = Clearance {
        memory: less.memory,
        compartments: less.compartments.clone(),
        ..Default::default()
    };
    if level(one) == 1 && level(other) == 1 {
        let shared = |c: &String| other.compartments.contains(c);
        both.compartments.retain(shared);
        if both.compartments.is_empty() {
            both.compartments = other.compartments.clone();
        }
    }
    both
}

/// The scope such a read runs in: never the owner's, the vault shut, and
/// without the saved copies of what is turned off.
pub(crate) fn answer_scope(access: &KeyAccess) -> ReadScope {
    let filter = match &access.reads {
        KeyReads::Unlimited => None,
        KeyReads::Within(filter) => Some(filter.clone()),
        KeyReads::Refused(_) => Some(CompartmentFilter::default()),
    };
    let name = access.agent.as_deref().unwrap_or("channel");
    let (sees, its) = saved_by(access);
    ReadScope::with_compartments(name, filter)
        .not_the_owner()
        .without_saved(sees, its)
}

/// An agent's access: its stop, its clearance and what it sees beside it,
/// narrowed by `own_filter` (its key's own limit, if it has one).
fn agent_access(
    state: &AppState,
    agent_id: String,
    own_filter: Option<CompartmentFilter>,
) -> KeyAccess {
    let refused = |agent: Option<String>, why: &str| KeyAccess {
        agent,
        reads: KeyReads::Refused(why.into()),
        live: Live::default(),
    };
    let agent = Some(agent_id.clone());
    if !matches!(state.store.agent(&agent_id), Ok(Some(_))) {
        return refused(agent, "this key's agent doesn't live on this node");
    }
    // A STOPPED AGENT'S KEY READS AND WRITES NOTHING (v80, supervision.rs):
    // refused while the stop holds, never revoked — a start brings it back
    if state.store.agent_stopped(&agent_id) {
        return refused(
            agent,
            "this agent is stopped — the owner starts it again on the Agents page",
        );
    }
    match state.store.agent_clearance_is_set(&agent_id) {
        Ok(false) => {
            return refused(
                agent,
                "this agent is cleared for none of your record (no clearance is set — choose what \
                 it can read on the Agents page)",
            )
        }
        Ok(true) => {}
        Err(_) => return refused(agent, "this agent's clearance couldn't be read"),
    }
    // what it sees beside its memories; a row that can't be read fails the
    // request, never opens a kind
    let Ok(sees) = state.store.agent_sees(&agent_id) else {
        return refused(agent, "what this agent can see couldn't be read");
    };
    let mut clearance = Clearance::nothing();
    let own_limit = own_filter.clone();
    let reads = match state.store.resolve_clearance(&agent_id) {
        Ok(resolved) => match (
            {
                clearance = resolved.clearance.clone();
                resolved.read_access()
            },
            own_filter,
        ) {
            // no memory, but other kinds of data the owner turned on: no
            // memory passes the filter, and each kind has its own rules
            (ReadAccess::Nothing, _) if sees.any() => {
                KeyReads::Within(CompartmentFilter::default())
            }
            (ReadAccess::Nothing, _) => {
                KeyReads::Refused("this agent is cleared for none of your record".into())
            }
            (ReadAccess::Everything, None) => KeyReads::Unlimited,
            (ReadAccess::Everything, Some(own)) => KeyReads::Within(own),
            (ReadAccess::Within(filter), None) => KeyReads::Within(filter),
            (ReadAccess::Within(filter), Some(own)) => KeyReads::Within(own.and(filter)),
        },
        Err(_) => KeyReads::Refused("this agent's clearance couldn't be read".into()),
    };
    let areas = match (areas_of(&clearance, &reads), own_limit) {
        // the key's own limit holds for these too
        (Some(areas), Some(own)) if clearance.memory == MemoryLevel::None => Some(own.and(areas)),
        (areas, _) => areas,
    };
    KeyAccess {
        agent,
        reads,
        live: Live {
            sees,
            clearance,
            areas,
            answering: None,
        },
    }
}

/// May this agent read anything at all (is it cleared for more than none,
/// or was another kind of data turned on for it)? Fails closed.
pub fn may_read_memory(state: &AppState, agent_id: &str) -> bool {
    state
        .store
        .agent_clearance(agent_id)
        .is_ok_and(|c| c.memory != MemoryLevel::None)
        || state.store.agent_sees(agent_id).is_ok_and(|s| s.any())
}

/// Save an agent's clearance (the caller has checked the owner and the
/// vault). `none` takes its key away at once.
pub fn set_clearance(
    state: &AppState,
    agent_id: &str,
    clearance: &Clearance,
    actor: &Actor,
) -> Result<Clearance> {
    let stored = state
        .store
        .agent_clearance_set(actor, agent_id, clearance)?;
    enforce(state);
    crate::bus::touch(state, "operational.changed");
    Ok(stored)
}

/// Every agent configured here that is cleared for none of the record
/// has no key: revoked, its secret blanked. Run after a clearance is set
/// here, after one arrives by sync, and on the runner's tick — the key is
/// refused in the meantime either way (`key_reads`). Only a clearance that
/// READS as none takes the key away: one this build can't read (a newer
/// node's form) or a failed read only refuses the key's requests, which
/// ends by itself when it can be read again — a revoked key doesn't come
/// back.
pub fn enforce(state: &AppState) {
    let actor = Actor::new("system:clearance");
    for agent in state.store.agents().unwrap_or_default() {
        let holds_key = agent.key_id.is_some() || super::secret(&agent.id, "KEY").is_some();
        if holds_key
            && state
                .store
                .agent_cleared_for_none(&agent.id)
                .unwrap_or(false)
        {
            drop_key(state, &agent, &actor);
        }
    }
}

fn drop_key(state: &AppState, agent: &AgentRow, actor: &Actor) {
    if let Some(key) = &agent.key_id {
        let _ = state.store.revoke_api_key(actor, key);
    }
    if super::secret(&agent.id, "KEY").is_some() {
        let _ = hearthloom_core::secrets::set_env_vars(
            state.home.root(),
            &[(&super::secret_var(&agent.id, "KEY"), "")],
        );
    }
    let _ = state.store.clear_agent_key(&agent.id);
}

/// An agent whose key was limited to life areas before clearances existed
/// (`config.areas`, node-local) keeps exactly those areas: they become its
/// clearance, once, so they sync and its next key carries them. Does
/// nothing once a clearance is set — a new agent has `none` stored when it
/// is made (v77) and the v77 migration stored one for every agent hosted
/// then, so this reaches only an agent an older node moved here without a
/// clearance, giving it the areas it read there.
pub fn adopt_legacy_areas(state: &AppState, agent: &AgentRow) {
    if state
        .store
        .agent_clearance_is_set(&agent.id)
        .unwrap_or(true)
    {
        return;
    }
    let areas: Vec<String> = agent.config["areas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    if areas.is_empty() {
        return;
    }
    if let Ok(clearance) =
        Clearance::check(&json!({"memory": "compartments", "compartments": areas}))
    {
        let _ =
            state
                .store
                .agent_clearance_set(&Actor::new("system:clearance"), &agent.id, &clearance);
    }
}

/// The clearance a key reads under, as the flow check takes it.
pub(super) fn resolved_for_key(agent_id: &str, reads: &KeyReads) -> ResolvedClearance {
    let (memory, filter) = match reads {
        KeyReads::Unlimited => (MemoryLevel::All, None),
        KeyReads::Within(f) => (MemoryLevel::Compartments, Some(f.clone())),
        KeyReads::Refused(_) => (MemoryLevel::None, None),
    };
    ResolvedClearance {
        agent_id: agent_id.to_string(),
        clearance: Clearance {
            memory,
            // of two limits joined, only what both name
            compartments: filter
                .as_ref()
                .map(CompartmentFilter::common_labels)
                .unwrap_or_default(),
            ..Default::default()
        },
        filter,
    }
}

/// What a read handed back: every `id` / `episode_id` / `entity_id` that
/// names an episode (`ep_…`, into `episodes`) or an entity (`en_…`, into
/// `entities` — a hop's far end, a day's edge ends), anywhere in the
/// result (never ids quoted inside a body).
fn returned_ids(value: &Value, episodes: &mut Vec<String>, entities: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v) {
                    ("id" | "episode_id" | "entity_id", Value::String(id))
                        if id.starts_with("ep_") =>
                    {
                        episodes.push(id.clone())
                    }
                    ("id" | "episode_id" | "entity_id", Value::String(id))
                        if id.starts_with("en_") =>
                    {
                        entities.push(id.clone())
                    }
                    _ => returned_ids(v, episodes, entities),
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|v| returned_ids(v, episodes, entities)),
        _ => {}
    }
}

/// THE MCP BACKSTOP: every read an agent's key makes through MCP is
/// checked again, item by item, with the flow check — under the clearance
/// the key read under: the memories it returned and the graph's entities
/// beside them. The SQL filter should already have kept everything else
/// out; a refusal here means a read path lacks its guard, so nothing is
/// returned and the gap is logged. (Names a summary shows without their
/// ids can't be checked here: those read paths guard them themselves.)
/// `access` is what the middleware resolved for this request
/// (`key_access`), never resolved again here.
pub fn check_read(
    state: &AppState,
    access: &KeyAccess,
    result: &Value,
) -> std::result::Result<(), String> {
    let Some(agent_id) = &access.agent else {
        return Ok(());
    };
    let reads = &access.reads;
    if let KeyReads::Refused(why) = reads {
        return Err(why.clone());
    }
    let (mut episodes, mut entities) = (Vec::new(), Vec::new());
    returned_ids(result, &mut episodes, &mut entities);
    if episodes.is_empty() && entities.is_empty() {
        return Ok(());
    }
    let unchecked = |_| "what this read returned couldn't be checked".to_string();
    let mut labels = state.store.episode_labels(&episodes).map_err(unchecked)?;
    labels.extend(state.store.entity_labels(&entities).map_err(unchecked)?);
    let (sees, its) = saved_by(access);
    if let Some(off) = sees.hides_saved(its) {
        if labels.iter().any(|l| off.hides(l)) {
            return Err("it holds a saved copy of something switched off for it".into());
        }
    }
    let resolved = resolved_for_key(agent_id, reads);
    flow_check(&labels, &resolved, Channel::Read).inspect_err(|why| {
        tracing::warn!("agent {agent_id}: a read returned what its clearance refuses ({why})");
    })
}

/// Does a request with this access read RESTRICTED (Ask, `rlm::AskReach`):
/// by an agent's key (whatever its clearance), or under a compartment
/// filter? A refused access is restricted too (it reads nothing).
pub fn reads_restricted(access: &KeyAccess) -> bool {
    access.agent.is_some() || !matches!(access.reads, KeyReads::Unlimited)
}

/// ASK'S BACKSTOP for a restricted ask (`rlm.rs`, the twin of MCP's
/// `check_read`): of the memories (`episodes`) and graph entities
/// (`entities`) a handle read, those the flow check refuses under the
/// access the middleware resolved for this request — an agent's key under
/// its clearance as the key reads it, any other limited key under its own
/// compartments. The handle drops them before the model sees anything; a
/// refusal here means a read path lacks its guard, so it is logged. Fails
/// closed: an id with no label read back is refused, and labels that can't
/// be read at all refuse the whole read (`Err`).
pub fn refused_reads(
    state: &AppState,
    access: &KeyAccess,
    episodes: &[String],
    entities: &[String],
) -> std::result::Result<std::collections::BTreeSet<String>, String> {
    if let KeyReads::Refused(why) = &access.reads {
        return Err(why.clone());
    }
    let mut refused = std::collections::BTreeSet::new();
    if episodes.is_empty() && entities.is_empty() {
        return Ok(refused);
    }
    let unchecked = |_| "what this read returned couldn't be checked".to_string();
    let mut labels = state.store.episode_labels(episodes).map_err(unchecked)?;
    labels.extend(state.store.entity_labels(entities).map_err(unchecked)?);
    // who the flow check reads for: the agent, or a key that is no agent's
    let reader = access.agent.as_deref().unwrap_or("key");
    let resolved = resolved_for_key(reader, &access.reads);
    let (sees, its) = saved_by(access);
    let off = sees.hides_saved(its);
    let mut labelled = std::collections::BTreeSet::new();
    for label in &labels {
        let Some(id) = &label.id else { continue };
        labelled.insert(id.clone());
        // a saved copy of a kind the owner turned off
        if off.as_ref().is_some_and(|off| off.hides(label)) {
            refused.insert(id.clone());
            continue;
        }
        if let Err(why) = flow_check(std::slice::from_ref(label), &resolved, Channel::Read) {
            tracing::warn!("{reader}: an ask read what its access refuses ({why})");
            refused.insert(id.clone());
        }
    }
    for id in episodes.iter().chain(entities) {
        if !labelled.contains(id) {
            refused.insert(id.clone());
        }
    }
    Ok(refused)
}

/// May an earlier turn of a restricted asker's conversation be replayed to
/// it now? Only when every memory and entity that turn read is one this
/// request may still read (a clearance narrowed since, a memory moved into
/// the vault): its answer can quote them. What a turn read is what each of
/// its lookups recorded it returned, by id (`rlm::Shown`, the step's
/// `shown`) — graph names included, and whatever a clipped trace cut —
/// never ids read back from the result's text. A lookup that ran and
/// recorded no ids (an unrestricted turn, a step this build didn't write)
/// can't be checked, and an id the record no longer holds is refused
/// (`refused_reads`). Fails closed. A turn also drew on the answers
/// before it: the caller withholds every turn after one this refuses
/// (`http::run_ask`).
pub fn turn_still_readable(state: &AppState, access: &KeyAccess, transcript: &Value) -> bool {
    let (mut episodes, mut entities) = (Vec::new(), Vec::new());
    for step in transcript.as_array().into_iter().flatten() {
        if !matches!(step["kind"].as_str(), Some("tool" | "seed")) {
            continue;
        }
        // a lookup that failed returned nothing (a source read in place says
        // only `looks::UNREAD` to a restricted ask, never its own error)
        if step["failed"] == true {
            continue;
        }
        let shown = &step["shown"];
        // a lookup beside the memories (looks.rs): its kind still on, and
        // each thing it showed still there for this reader
        if !shown["look"].is_null() {
            if !super::looks::still_shown(state, access, &shown["look"]) {
                return false;
            }
            continue;
        }
        let (Some(read), Some(named)) =
            (shown["episodes"].as_array(), shown["entities"].as_array())
        else {
            return false;
        };
        for (ids, into) in [(read, &mut episodes), (named, &mut entities)] {
            for id in ids {
                let Some(id) = id.as_str() else {
                    return false;
                };
                into.push(id.to_string());
            }
        }
    }
    episodes.sort();
    episodes.dedup();
    entities.sort();
    entities.dedup();
    refused_reads(state, access, &episodes, &entities).is_ok_and(|refused| refused.is_empty())
}

/* ————— briefs ————— */

/// What an ask read and said, for the brief check: the owner's own words
/// in the conversation, the labels of everything it read, and the labels
/// of the outside text that tainted it.
#[derive(Debug, Clone, Default)]
pub struct AskReads {
    pub owner_words: Vec<String>,
    pub evidence: Vec<ContentLabel>,
    pub taint_labels: Vec<ContentLabel>,
}

/// How many memory references a cut-back brief carries.
const BRIEF_REFERENCES: usize = 20;

/// A brief as it goes to an agent: its text, why it was cut back (None =
/// Ask's own, as written) and the labels of what it carries — kept on the
/// task (`brief_labels`) so the runner checks them again at dispatch.
#[derive(Debug, Clone)]
pub struct Brief {
    pub text: String,
    pub limited: Option<String>,
    pub labels: Vec<ContentLabel>,
}

/// An agent's clearance as this node knows it now; one that can't be
/// read is none (fail closed).
pub(crate) fn current_clearance(state: &AppState, agent_id: &str) -> ResolvedClearance {
    state
        .store
        .resolve_clearance(agent_id)
        .unwrap_or_else(|_| ResolvedClearance {
            agent_id: agent_id.to_string(),
            clearance: Clearance::nothing(),
            filter: None,
        })
}

/// The read scope of an agent's own reads, for lookups made on its
/// behalf: its compartments (none for `all`) and a viewer that never
/// holds an unlock, so the vault stays shut whoever asked.
fn agent_read_scope(resolved: &ResolvedClearance) -> ReadScope {
    let filter = match resolved.read_access() {
        ReadAccess::Within(filter) => Some(filter),
        ReadAccess::Everything => None,
        // never used to read for an agent of none; admit nothing anyway
        ReadAccess::Nothing => Some(CompartmentFilter::default()),
    };
    ReadScope::with_compartments(&format!("agent:{}", resolved.agent_id), filter).not_the_owner()
}

/// The owner's words, once each, in order — the request ALWAYS last, so a
/// brief built from them (and one rebuilt at dispatch from their labels)
/// names the request as what the owner asked: an earlier turn the request
/// repeats is left out, never kept in the request's place.
fn owner_words_with(earlier: &[String], request: &str) -> Vec<String> {
    let request = request.trim();
    let mut words: Vec<String> = Vec::new();
    for w in earlier.iter().map(|w| w.trim()) {
        if !w.is_empty() && w != request && !words.iter().any(|x| x == w) {
            words.push(w.to_string());
        }
    }
    words.push(request.to_string());
    words
}

/// The memories a cut-back brief may name, each with its label: every one
/// the ask read that passes the flow check alone AND that a read under the
/// agent's own scope still finds when its title is fetched — so one moved
/// into the vault, or out of the agent's compartments, after it was
/// labelled is left out. None for an agent cleared for none.
fn references(
    state: &AppState,
    resolved: &ResolvedClearance,
    evidence: &[ContentLabel],
) -> Vec<(String, ContentLabel)> {
    let mut out = Vec::new();
    if resolved.clearance.memory == MemoryLevel::None {
        return out;
    }
    let scope = agent_read_scope(resolved);
    let _as_the_agent = scope.enter();
    for label in evidence.iter().filter(|l| l.kind == "episode") {
        if out.len() >= BRIEF_REFERENCES {
            break;
        }
        let Some(id) = &label.id else { continue };
        if out
            .iter()
            .any(|(_, l): &(String, ContentLabel)| l.id == label.id)
        {
            continue;
        }
        if flow_check(std::slice::from_ref(label), resolved, Channel::Brief).is_err() {
            continue;
        }
        if let Ok(Some(ep)) = state.store.episode(id) {
            let day = ep.event_time.as_deref().map(|t| t.get(..10).unwrap_or(t));
            out.push((
                format!(
                    "- {id} — {} ({}{})",
                    hearthloom_core::one_line(&ep.title)
                        .chars()
                        .take(120)
                        .collect::<String>(),
                    ep.source,
                    day.map(|d| format!(", {d}")).unwrap_or_default()
                ),
                label.clone(),
            ));
        }
    }
    out
}

/// A brief of the owner's own words — and, for an agent with memory, the
/// memories it may read — with the card's note saying why.
fn cut_back(
    state: &AppState,
    agent: &AgentRow,
    resolved: &ResolvedClearance,
    words: &[String],
    evidence: &[ContentLabel],
    why: &str,
    at_dispatch: bool,
) -> Brief {
    let (latest, earlier) = words
        .split_last()
        .map_or(("", &[][..]), |(l, e)| (l.as_str(), e));
    let mut text = format!("The owner asked:\n{latest}\n");
    if !earlier.is_empty() {
        text.push_str("\nEarlier in the same conversation the owner said:\n");
        for w in earlier {
            text.push_str(&format!("- {}\n", hearthloom_core::one_line(w)));
        }
    }
    let mut labels: Vec<ContentLabel> =
        words.iter().map(|w| ContentLabel::owner_words(w)).collect();
    let refs = references(state, resolved, evidence);
    if !refs.is_empty() {
        text.push_str("\nMemories you may read for this (open them with your Hearthloom tools):\n");
        for (line, label) in &refs {
            text.push_str(line);
            text.push('\n');
            labels.push(label.clone());
        }
    }
    let refs_said = match refs.len() {
        0 => String::new(),
        1 => " and the one memory it may read".to_string(),
        n => format!(" and the {n} memories it may read"),
    };
    // something read in place is reason enough on its own (the flow check
    // refuses it at every clearance), so the card says that plainly
    let in_place = evidence.iter().find(|l| l.is_read_in_place());
    let limited = match (resolved.clearance.memory, in_place) {
        (MemoryLevel::None, _) => format!(
            "{} is cleared for none of your record, so it was told only your own words.",
            agent.name
        ),
        (_, Some(label)) => format!(
            "{} drew on {} — whether what it found there is private is decided only as it is \
             read, so {} can't be checked again before the task runs: {} was told your own \
             words{refs_said}.",
            if at_dispatch {
                "The ask behind this task"
            } else {
                "Ask's answer"
            },
            label.describe(),
            if at_dispatch {
                "its brief"
            } else {
                "Ask's brief"
            },
            agent.name,
        ),
        _ => format!(
            "{} more than {} may see{} ({why}), so it was told your own words{refs_said}.",
            if at_dispatch {
                "Its brief drew on"
            } else {
                "Ask's brief drew on"
            },
            agent.name,
            if at_dispatch { " now" } else { "" },
        ),
    };
    Brief {
        text,
        limited: Some(limited),
        labels,
    }
}

/// The brief an agent may be told. Ask's own brief stands only when the
/// flow check passes for everything behind it: the words Ask wrote (they
/// can draw on anything in its prompt) and every label of what the ask
/// read — and when those labels are few enough to keep on the task
/// (`MAX_BRIEF_LABELS`), since dispatch checks the brief again from them.
/// An ask that read anything through a virtual-source handle (mail, a
/// mount) never passes, at any clearance (`READ_IN_PLACE`).
/// Otherwise the agent is told the owner's own words — and, for an agent
/// with memory, which of the memories the ask read it may look at itself,
/// each checked alone and fetched under its own scope.
pub fn brief_for(
    state: &AppState,
    agent: &AgentRow,
    request: &str,
    ask_brief: &str,
    reads: &AskReads,
    sensitive: bool,
) -> Brief {
    let resolved = current_clearance(state, &agent.id);
    let words = owner_words_with(&reads.owner_words, request);
    let mut labels: Vec<ContentLabel> =
        words.iter().map(|w| ContentLabel::owner_words(w)).collect();
    labels.push(ContentLabel::ask_wrote(!sensitive));
    for label in &reads.evidence {
        if labels.len() > MAX_BRIEF_LABELS {
            break;
        }
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    let checked = if labels.len() > MAX_BRIEF_LABELS {
        Err(format!(
            "over {MAX_BRIEF_LABELS} things it read — more than a task can check again before it runs"
        ))
    } else {
        flow_check(&labels, &resolved, Channel::Brief)
    };
    match checked {
        Ok(()) => Brief {
            text: ask_brief.to_string(),
            limited: None,
            labels,
        },
        Err(why) => cut_back(
            state,
            agent,
            &resolved,
            &words,
            &reads.evidence,
            &why,
            false,
        ),
    }
}

/// THE FLOW CHECK AT DISPATCH. A brief was checked for its agent's
/// clearance when it was written; it runs later — after an approval, a
/// wait for a Claude account, a restart, or on another node that a newer
/// clearance reached first. Right before the brief is handed over, the
/// labels of what it carries are read again from the record and checked
/// against the agent's CURRENT clearance. One that no longer passes is
/// cut back to the owner's words (and the memories the agent may read
/// now), saved on the task with the reason, and that is what goes. A task
/// whose labels weren't recorded (an older node made it) counts as Ask's
/// own text; labels that can't be read again let nothing but the owner's
/// words through. Where the task's note is all that may not go, it alone is
/// taken out (given_note.rs).
pub fn brief_at_dispatch(state: &AppState, agent: &AgentRow, task: &AgentTaskRow) -> AgentTaskRow {
    let resolved = current_clearance(state, &agent.id);
    let recorded = if task.brief_labels.is_empty() {
        vec![ContentLabel::ask_wrote(!task.sensitive)]
    } else {
        task.brief_labels.clone()
    };
    let now = state
        .store
        .labels_read_again(&recorded)
        .unwrap_or_else(|_| {
            vec![ContentLabel::unlabeled(
                "what the brief drew on, which couldn't be read again",
                false,
            )]
        });
    let why = match flow_check(&now, &resolved, Channel::Brief) {
        Ok(()) => return task.clone(),
        Err(why) => why,
    };
    let (given, rest): (Vec<_>, Vec<_>) = now.iter().cloned().partition(|l| l.kind == GIVEN_NOTE);
    let only_the_note = !given.is_empty()
        && !rest.is_empty()
        && flow_check(&rest, &resolved, Channel::Brief).is_ok();
    if let Some(brief) = given_note::taken_out(state, agent, task).filter(|_| only_the_note) {
        tracing::info!(
            "agent {}: task {}'s note may not go to it now, taken out before dispatch",
            agent.id,
            task.id
        );
        return keep_brief(state, task, brief);
    }
    // the owner's words as recorded with the brief (each whole in its
    // label), the request itself last — wherever its label sits
    let earlier: Vec<String> = recorded
        .iter()
        .filter(|l| l.kind == OWNER_WORDS)
        .filter_map(|l| l.what.clone())
        .collect();
    let words = owner_words_with(&earlier, &task.request);
    let mut brief = cut_back(state, agent, &resolved, &words, &now, &why, true);
    if let Some(end) = given_note::ends_with(task) {
        brief.text.push_str(&format!("\n{end}"));
    }
    if let (Some(limited), true) = (&mut brief.limited, holds_note(task)) {
        limited.push_str(" The task's note wasn't sent.");
    }
    tracing::info!(
        "agent {}: task {}'s brief no longer passes its clearance, cut back before dispatch",
        agent.id,
        task.id
    );
    keep_brief(state, task, brief)
}

fn holds_note(task: &AgentTaskRow) -> bool {
    task.brief_labels.iter().any(|l| l.kind == GIVEN_NOTE)
}

/// A brief changed right before its run: saved on its task, and what goes.
fn keep_brief(state: &AppState, task: &AgentTaskRow, brief: Brief) -> AgentTaskRow {
    match state.store.set_agent_task_brief(
        &Actor::new("system:clearance"),
        &task.id,
        &brief.text,
        brief.limited.as_deref(),
        &brief.labels,
    ) {
        Ok(saved) => {
            crate::bus::touch(state, "operational.changed");
            saved
        }
        // not saved: what goes is still the cut-back brief
        Err(_) => AgentTaskRow {
            brief: brief.text,
            brief_limited: brief.limited,
            brief_labels: brief.labels,
            ..task.clone()
        },
    }
}

/// Labels of everything a transcript shows an ask read (its seed search
/// and every tool step), computed from what the record holds. Fails
/// closed: what has no id to label — raw queries, friends' answers, graph
/// names, a result cut short in the trace — is labelled as such, area
/// unknown; what a virtual-source handle read is labelled read in place,
/// which no brief carries — even when the lookup failed, since its error
/// can quote the source (`rlm::reads_in_place`). Any other step read
/// nothing only when the run recorded it as failed (`failed`); its text
/// never says so — a mounted file, a mail or a friend's answer can begin
/// "TOOL ERROR" — and a step recorded before that was noted counts as
/// having run. `locked`: the ask ran with the vault locked.
pub fn transcript_reads(state: &AppState, transcript: &Value, locked: bool) -> Vec<ContentLabel> {
    let mut episodes: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    // notes read as notes (a search hit, a raw query) — a board among them
    // was read by its index, which holds its agents' entries
    let mut indexed: Vec<String> = Vec::new();
    // what the board entries Ask was shown carry, read again below
    let mut carried: Vec<ContentLabel> = Vec::new();
    let mut other: Vec<ContentLabel> = Vec::new();
    for step in transcript.as_array().into_iter().flatten() {
        if !matches!(step["kind"].as_str(), Some("tool" | "seed")) {
            continue;
        }
        let Some(tool) = step["tool"].as_str() else {
            continue;
        };
        let result = step["result_full"]
            .as_str()
            .or_else(|| step["result_preview"].as_str())
            .unwrap_or("");
        // a failed lookup in place counts as read: the model was shown its
        // error, which the source can write (`rlm::reads_in_place`)
        if step["failed"] == true && !crate::rlm::reads_in_place(tool) {
            continue;
        }
        if result.contains("[result clipped at 24KB") || step["result_full"].is_null() {
            other.push(ContentLabel::unlabeled(
                "a long result, cut short in the trace",
                locked,
            ));
        }
        // a restricted ask's look beside the memories says what it read
        // itself (`looks::Found::labels`)
        if !step["shown"]["look"].is_null() {
            match serde_json::from_value::<Vec<ContentLabel>>(step["shown"]["labels"].clone()) {
                Ok(labels) => other.extend(labels),
                Err(_) => other.push(ContentLabel::unlabeled("what a lookup read", locked)),
            }
            continue;
        }
        match tool {
            t if crate::rlm::is_friend_tool(t) => {
                let friend = step["args"]["friend"].as_str().unwrap_or("a friend");
                other.push(ContentLabel::outside(
                    &format!("{friend}'s Hearthloom (another person wrote it)"),
                    locked,
                ));
            }
            // read in place through a virtual-source handle — archived
            // mail, the `gmail` source, HearthFS and other mounts, here or
            // on another node: never in a brief, whatever the clearance
            // (`origin` gets here only when it failed: its item's id names
            // the source)
            "origin" => other.push(ContentLabel::read_in_place(
                step["args"]["source"]
                    .as_str()
                    .or_else(|| step["args"]["id"].as_str()?.split(':').nth(1))
                    .unwrap_or("?"),
                locked,
            )),
            "vsearch" | "vfetch" | "vquery" => other.push(ContentLabel::read_in_place(
                step["args"]["source"].as_str().unwrap_or("?"),
                locked,
            )),
            "sql" | "map" => {
                other.push(ContentLabel::unlabeled("a raw query of the record", locked))
            }
            "traverse" => {
                let own = crate::rlm::traverse_names_are_own(result);
                let mut label = ContentLabel::unlabeled("names in the knowledge graph", locked);
                label.outside = !own;
                other.push(label);
            }
            // a day's view names each memory's people, places and things
            // and the relations among them: graph names, as for traverse
            "recall" if day_shows_names(&step["args"], result) => other.push(
                ContentLabel::unlabeled("names in the knowledge graph (a day's view)", locked),
            ),
            "llm_usage" | "sharing" => other.push(ContentLabel::unlabeled(
                "Hearthloom's own records (usage, sharing)",
                locked,
            )),
            // a board Ask read (agents/coordinator.rs): the board itself by
            // its note id, below (`note_labels`: what it holds reaches only
            // a reader cleared for it); each entry an agent wrote whose text
            // the result SHOWED carries its own labels — its writer's words
            // and clearance, the boards and outside text it carried — read
            // from the record, and read again below; a refused or withheld
            // one, whose text wasn't shown, carries nothing
            // (`shown_entry_ids`). One trimmed since, or no longer held,
            // lost what it carried: it counts as record content no label
            // can be read for (fail closed). The owner's entries carry
            // nothing but their words.
            // an ember's recipe Ask was shown (agents/coordinator.rs
            // `recipes`) is its publisher's words at the text adopted: a
            // brief carries them as such (the owner's recipes are notes,
            // labelled by their ids below)
            "recipes" => {
                let held = state.store.usable_ember_contributions().unwrap_or_default();
                // each recipe is one line, `- <id> "<title>" …` (an item's
                // path can hold spaces: matched as the line's start)
                for line in result.lines().filter(|l| l.starts_with("- ember:")) {
                    let found = held.iter().find(|c| {
                        c.kind == "recipe"
                            && line.starts_with(&format!("- ember:{}:{} \"", c.ember, c.item))
                    });
                    match found {
                        Some(c) => carried.push(ContentLabel::package_words(&c.ember, &c.digest)),
                        None => other.push(ContentLabel::unlabeled(
                            "an ember's recipe no longer held",
                            locked,
                        )),
                    }
                }
            }
            // what agents told the owner: what each line carries, and the
            // line itself, so that a brief asks again whether it may be read
            "messages" => carried.extend(super::agent_log::labels_of_result(state, result, locked)),
            "board" => {
                for id in super::coordinator::shown_entry_ids(result) {
                    match state.store.board_entry(&id) {
                        Ok(Some(entry)) if entry.by_owner() => {}
                        Ok(Some(entry)) if entry.status == "trimmed" => {
                            other.push(ContentLabel::unlabeled(
                                "a board entry trimmed since it was read",
                                locked,
                            ))
                        }
                        Ok(Some(entry)) => carried.extend(
                            entry
                                .carried_labels()
                                .into_iter()
                                .filter(|l| l.kind != hearthloom_core::store::OWNER_WORDS),
                        ),
                        Ok(None) => other.push(ContentLabel::unlabeled(
                            "a board entry no longer held",
                            locked,
                        )),
                        Err(_) => other.push(ContentLabel::unlabeled(
                            "a board entry whose labels couldn't be read",
                            locked,
                        )),
                    }
                }
            }
            _ => {}
        }
        episodes.extend(crate::rlm::episode_ids_in(result));
        let found = crate::rlm::note_ids(result);
        if tool != "board" {
            indexed.extend(found.iter().cloned());
        }
        notes.extend(found);
    }
    // what the entries carry as the record has it NOW (a memory one carries
    // moved into the vault since it was written), as dispatch reads it
    if !carried.is_empty() {
        match state.store.labels_read_again(&carried) {
            Ok(now) => other.extend(now),
            Err(_) => {
                other.extend(carried);
                other.push(ContentLabel::unlabeled(
                    "board entries whose labels couldn't be read again",
                    locked,
                ));
            }
        }
    }
    let mut labels = match state.store.episode_labels(&episodes) {
        Ok(labels) => labels,
        Err(_) if episodes.is_empty() => Vec::new(),
        Err(_) => vec![ContentLabel::unlabeled(
            "memories whose labels couldn't be read",
            locked,
        )],
    };
    match state.store.note_labels(&notes) {
        Ok(found) => labels.extend(found),
        Err(_) if notes.is_empty() => {}
        Err(_) => labels.push(ContentLabel::unlabeled(
            "notes whose labels couldn't be read",
            locked,
        )),
    }
    // a board read as a note: the agents' entries its index holds
    match state.store.board_index_labels(&indexed) {
        Ok(found) => other.extend(found),
        Err(_) if indexed.is_empty() => {}
        Err(_) => other.push(ContentLabel::unlabeled(
            "a board's entries whose labels couldn't be read",
            locked,
        )),
    }
    for label in other {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// Whether a `recall` step was a day's view (`date`, as `rlm::run_tool`
/// reads it) that shows graph names: entities beside its memories, or the
/// relations valid that day. One that can't be read back (cut short)
/// counts as showing them.
fn day_shows_names(args: &Value, result: &str) -> bool {
    if args["date"].as_str().is_none() {
        return false;
    }
    let Ok(day) = serde_json::from_str::<Value>(result) else {
        return true;
    };
    let listed = |v: &Value| v.as_array().is_some_and(|a| !a.is_empty());
    listed(&day["valid_edges"])
        || day["episodes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| listed(&e["entities"]))
}

/// The labels among these that are outside text — what taints.
pub fn outside_labels(labels: &[ContentLabel]) -> Vec<ContentLabel> {
    let mut out: Vec<ContentLabel> = Vec::new();
    for label in labels.iter().filter(|l| l.outside) {
        if !out.contains(label) {
            out.push(label.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use hearthloom_core::store::{Access, AgentIn, KeyGrants};
    use tower::ServiceExt;

    fn state() -> (AppState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        (state, tmp)
    }

    /// What a scoped key's requests read under (`key_access`'s reads).
    fn key_reads(state: &AppState, claims: &ApiKeyClaims) -> KeyReads {
        key_access(state, claims).reads
    }

    fn owner() -> Actor {
        Actor::new("human:dashboard")
    }

    /// An agent Ask may hand work to (these tests are about its briefs).
    fn agent(state: &AppState, name: &str) -> AgentRow {
        let agent = state
            .store
            .save_agent(
                &owner(),
                None,
                &AgentIn {
                    name: name.into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: Some(true),
                },
            )
            .unwrap();
        crate::agents::let_ask_use(state, &agent.id);
        agent
    }

    fn clear(state: &AppState, agent: &AgentRow, raw: Value) {
        let c = Clearance::check(&raw).unwrap();
        set_clearance(state, &agent.id, &c, &owner()).unwrap();
    }

    /// The key `mint_agent_key` makes (its secret kept here, not sealed:
    /// tests never touch the keychain), recorded on the agent.
    fn agent_key(state: &AppState, agent: &AgentRow) -> (String, String) {
        let grants = KeyGrants {
            memory: Access::Read,
            tasks: Access::Read,
            notes: Access::Read,
            agent: Some(agent.id.clone()),
            ..Default::default()
        };
        let (row, secret) = state
            .store
            .create_api_key_scoped(
                &owner(),
                &format!("agent:{}", agent.name),
                &[],
                None,
                Some(&grants),
            )
            .unwrap();
        state
            .store
            .set_agent_credentials(&agent.id, Some(&row.id), None)
            .unwrap();
        (row.id, secret)
    }

    /// Store memories: (source, ref, area, title words).
    fn remember(state: &AppState, items: &[(&str, &str, &str, &str)]) -> Vec<String> {
        let drafts = items
            .iter()
            .map(|(source, r, area, title)| hearthloom_core::EpisodeDraft {
                source: source.to_string(),
                source_ref: r.to_string(),
                kind: "note".into(),
                title: title.to_string(),
                body: format!("{title} — written down"),
                event_time: hearthloom_core::EventTime::parse_rfc3339(
                    "2026-05-01T09:00:00Z",
                    hearthloom_core::TimeUncertainty::Exact,
                )
                .unwrap(),
                trust: "self".into(),
                scope: Some(area.to_string()),
                entities: vec![],
                edges: vec![],
            })
            .collect();
        state
            .store
            .apply_batch(
                &state.home,
                &hearthloom_core::IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: drafts,
                },
            )
            .unwrap();
        items
            .iter()
            .map(|(source, r, _, _)| hearthloom_core::ids::episode_id(source, r))
            .collect()
    }

    /// An MCP tool call through the whole router with a bearer key: the
    /// tool's result text, or the error text.
    async fn mcp_call(
        state: &AppState,
        secret: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<String, String> {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": tool, "arguments": arguments}})
                .to_string(),
            ))
            .unwrap();
        let res = crate::http::router(state.clone())
            .oneshot(request)
            .await
            .unwrap();
        if res.status() != StatusCode::OK {
            return Err(format!("status {}", res.status()));
        }
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let result = &body["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        if result["isError"] == json!(true) {
            return Err(text.to_string());
        }
        Ok(text.to_string())
    }

    /// An MCP search through the whole router with a bearer key: the ids
    /// it returned, or the error text.
    async fn mcp_search(
        state: &AppState,
        secret: &str,
        query: &str,
    ) -> Result<Vec<String>, String> {
        let text = mcp_call(state, secret, "search", json!({"query": query})).await?;
        let parsed: Value = serde_json::from_str(&text).unwrap();
        let mut ids: Vec<String> = parsed["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect();
        ids.sort();
        Ok(ids)
    }

    fn reads(state: &AppState, ids: &[String], words: &[&str], locked: bool) -> AskReads {
        let mut evidence = state.store.episode_labels(ids).unwrap();
        for label in &mut evidence {
            label.locked = locked;
        }
        AskReads {
            owner_words: words.iter().map(|w| w.to_string()).collect(),
            evidence,
            taint_labels: vec![],
        }
    }

    /// v77: an agent made now reads none of the record until the owner
    /// raises it — no key, its key refused, Ask's brief cut back to the
    /// owner's words — and so does one an older node moved here without a
    /// clearance (an agent with none stored reads as none).
    #[tokio::test]
    async fn test_a_new_agent_starts_with_no_memory_until_the_owner_raises_it() {
        let (state, _tmp) = state();
        let ids = remember(&state, &[("memory", "dock", "work", "dock schedule")]);
        let hand = agent(&state, "Hand");
        assert!(!may_read_memory(&state, &hand.id));
        let refused = crate::agents::mint_agent_key(&state, &hand, &owner()).unwrap_err();
        assert!(format!("{refused:#}").contains("none of your record"));
        let (_, stray) = agent_key(&state, &hand);
        assert!(mcp_search(&state, &stray, "dock").await.is_err());
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "book the dock",
            "The schedule says Tuesday is free; book it.",
            &["communicate".into()],
            Some("Hand"),
            None,
            &reads(&state, &ids, &[], true),
            None,
        )
        .unwrap();
        let brief = card["task"]["brief"].as_str().unwrap();
        assert!(brief.contains("book the dock"), "{brief}");
        assert!(
            !brief.contains("Tuesday") && !brief.contains(&ids[0]),
            "{brief}"
        );
        assert!(card["task"]["brief_limited"]
            .as_str()
            .unwrap()
            .contains("cleared for none"));
        // the owner raises it: its key reads, Ask's brief goes as written
        clear(&state, &hand, json!({"memory": "all"}));
        assert_eq!(mcp_search(&state, &stray, "dock").await.unwrap(), ids);
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "book the dock",
            "The schedule says Tuesday is free; book it.",
            &["communicate".into()],
            Some("Hand"),
            None,
            &reads(&state, &ids, &[], true),
            None,
        )
        .unwrap();
        assert!(card["task"]["brief"].as_str().unwrap().contains("Tuesday"));

        // moved here by an older node, with no clearance in the bundle and a
        // key where it was: none here, no key minted, a key refused
        let (src, _src_tmp) = self::state();
        let moved = agent(&src, "Moved");
        let mut held = moved.clone();
        held.key_id = Some("key_where_it_was".into());
        let bundle = json!({"agent": held, "clearance": null, "clearance_at": null});
        let installed = crate::agents::unpack(&state, &bundle).unwrap();
        assert!(!state.store.agent_clearance_is_set(&moved.id).unwrap());
        assert!(!may_read_memory(&state, &moved.id));
        assert!(installed.key_id.is_none(), "no key for an agent of none");
        let (_, moved_key) = agent_key(&state, &installed);
        let claims = state.store.verify_api_key(&moved_key).unwrap().unwrap();
        assert!(matches!(key_reads(&state, &claims), KeyReads::Refused(_)));
        assert!(mcp_search(&state, &moved_key, "dock").await.is_err());
    }

    #[tokio::test]
    async fn test_none_gives_no_key_and_a_brief_of_the_owners_words_only() {
        let (state, _tmp) = state();
        let ids = remember(&state, &[("memory", "plan", "work", "harbor plan")]);
        let hand = agent(&state, "Hand");
        clear(&state, &hand, json!({"memory": "all"}));
        // a key it held before is taken away, and refused even before that
        let (key_id, secret) = agent_key(&state, &hand);
        assert_eq!(mcp_search(&state, &secret, "harbor").await.unwrap(), ids);
        clear(&state, &hand, json!({"memory": "none"}));
        assert!(
            state.store.verify_api_key(&secret).unwrap().is_none(),
            "revoked"
        );
        assert!(state
            .store
            .agent(&hand.id)
            .unwrap()
            .unwrap()
            .key_id
            .is_none());
        let _ = key_id;
        assert!(!may_read_memory(&state, &hand.id));
        let refused = crate::agents::mint_agent_key(
            &state,
            &state.store.agent(&hand.id).unwrap().unwrap(),
            &owner(),
        )
        .unwrap_err();
        assert!(format!("{refused:#}").contains("none of your record"));
        // a key that slipped through (say, minted on another node before
        // the clearance arrived) is refused by the middleware
        let (_, stray) = agent_key(&state, &hand);
        let claims = state.store.verify_api_key(&stray).unwrap().unwrap();
        assert!(matches!(key_reads(&state, &claims), KeyReads::Refused(_)));
        assert!(mcp_search(&state, &stray, "harbor").await.is_err());

        // the brief: only the owner's words, whatever Ask wrote
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "email the harbor office about the plan",
            "Write to the harbor office. Their plan (ep_…) says the berth moves in May.",
            &["communicate".into()],
            Some("Hand"),
            None,
            &reads(&state, &ids, &["what's the harbor plan?"], true),
            None,
        )
        .unwrap();
        let task = &card["task"];
        let brief = task["brief"].as_str().unwrap();
        assert!(
            brief.contains("email the harbor office about the plan"),
            "{brief}"
        );
        assert!(brief.contains("what's the harbor plan?"), "{brief}");
        assert!(
            !brief.contains("berth"),
            "Ask's words never reach it: {brief}"
        );
        assert!(!brief.contains(&ids[0]), "no memory either: {brief}");
        assert!(task["brief_limited"]
            .as_str()
            .unwrap()
            .contains("cleared for none"));
    }

    #[tokio::test]
    async fn test_compartments_limit_mcp_reads_and_briefs() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("memory", "w1", "work", "lantern review"),
                ("substack", "s1", "personal", "lantern essay"),
                ("memory", "h1", "health", "lantern clinic"),
            ],
        );
        let (work, post, health) = (&ids[0], &ids[1], &ids[2]);
        let writer = agent(&state, "Writer");
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["source:substack"]}),
        );
        let (_, secret) = agent_key(&state, &writer);
        assert_eq!(
            mcp_search(&state, &secret, "lantern").await.unwrap(),
            vec![post.clone()]
        );
        // a clearance change takes effect at once, with the same key
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["source:substack", "area:work"]}),
        );
        let mut both = vec![work.clone(), post.clone()];
        both.sort();
        assert_eq!(mcp_search(&state, &secret, "lantern").await.unwrap(), both);

        // an area-limited key minted the old way reads as it always did
        let grants = KeyGrants {
            memory: Access::Read,
            areas: Some(vec!["health".into()]),
            ..Default::default()
        };
        let (_, old) = state
            .store
            .create_api_key_scoped(&owner(), "old-reader", &[], None, Some(&grants))
            .unwrap();
        assert_eq!(
            mcp_search(&state, &old, "lantern").await.unwrap(),
            vec![health.clone()]
        );

        // the brief: Ask's prose never goes as written; the agent gets the
        // owner's words and the memories it may read, each checked alone
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "turn the lantern essay into a talk",
            "Use the essay and the clinic notes (health) to write a talk.",
            &["files".into()],
            Some("Writer"),
            None,
            &reads(&state, &ids, &[], true),
            None,
        )
        .unwrap();
        let brief = card["task"]["brief"].as_str().unwrap();
        assert!(brief.contains("turn the lantern essay into a talk"));
        assert!(
            brief.contains(post.as_str()) && brief.contains(work.as_str()),
            "{brief}"
        );
        assert!(
            !brief.contains(health.as_str()),
            "outside its compartments: {brief}"
        );
        assert!(!brief.contains("clinic"), "{brief}");
        let note = card["task"]["brief_limited"].as_str().unwrap();
        assert!(note.contains("2 memories it may read"), "{note}");
    }

    #[tokio::test]
    async fn test_all_never_reaches_the_vault() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("memory", "p1", "work", "beacon roadmap"),
                ("memory", "v1", "private", "beacon secret"),
            ],
        );
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        let (_, secret) = agent_key(&state, &open);
        // the owner's vault is open — for the owner's viewer only
        {
            let _owner = hearthloom_core::store::enter_viewer("session:owner");
            state.store.vault_unlock(10);
        }
        assert_eq!(
            mcp_search(&state, &secret, "beacon").await.unwrap(),
            vec![ids[0].clone()]
        );
        // a brief that read a private memory is cut back, the private one
        // never named; a vault-open ask's prose never goes as written
        let card = crate::agents::propose_with(
            &state,
            None,
            true,
            "summarise the beacon work",
            "The secret says the beacon ships early.",
            &["read".into()],
            Some("Open"),
            None,
            &reads(&state, &ids, &[], false),
            None,
        )
        .unwrap();
        let brief = card["task"]["brief"].as_str().unwrap();
        assert!(
            !brief.contains("secret") && !brief.contains(&ids[1]),
            "{brief}"
        );
        assert!(brief.contains(&ids[0]), "{brief}");
        assert!(card["task"]["brief_limited"]
            .as_str()
            .unwrap()
            .contains("vault"));
        // a clean, vault-locked ask's brief goes to an `all` agent as written
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "summarise the beacon roadmap",
            "Summarise the beacon roadmap memory.",
            &["read".into()],
            Some("Open"),
            None,
            &reads(&state, &ids[..1], &[], true),
            None,
        )
        .unwrap();
        assert_eq!(
            card["task"]["brief"],
            "Summarise the beacon roadmap memory."
        );
        assert!(card["task"]["brief_limited"].is_null());
    }

    /// A memory relabelled after the ask labelled it — into the vault, or
    /// out of the agent's compartments — isn't named in a cut-back brief,
    /// even when the ask itself ran with the vault open: the references
    /// are fetched as the agent would read them.
    #[tokio::test]
    async fn test_brief_references_are_fetched_as_the_agent_reads() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("memory", "q1", "work", "quay ledger"),
                ("memory", "q2", "work", "quay schedule"),
                ("memory", "q3", "work", "quay roster"),
            ],
        );
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        let narrow = agent(&state, "Narrow");
        clear(
            &state,
            &narrow,
            json!({"memory": "compartments", "compartments": ["area:work"]}),
        );
        // labelled while all three were work…
        let labelled = reads(&state, &ids, &[], false);
        // …then one moves into the vault and one to health
        let owner = owner();
        state
            .store
            .set_episode_scopes(&owner, &ids[..1], "private")
            .unwrap();
        state
            .store
            .set_episode_scopes(&owner, &ids[1..2], "health")
            .unwrap();
        // the ask's viewer has its vault open
        let _me = hearthloom_core::store::enter_viewer("session:owner");
        state.store.vault_unlock(5);
        let brief = |to: &str| {
            crate::agents::propose_with(
                &state,
                None,
                true,
                "tidy the quay notes",
                "Ask's own prose about the quay.",
                &["read".into()],
                Some(to),
                None,
                &labelled,
                None,
            )
            .unwrap()["task"]["brief"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let to_open = brief("Open");
        assert!(
            !to_open.contains("quay ledger") && !to_open.contains(&ids[0]),
            "moved into the vault: {to_open}"
        );
        assert!(
            to_open.contains(&ids[1]) && to_open.contains(&ids[2]),
            "{to_open}"
        );
        let to_narrow = brief("Narrow");
        assert!(
            !to_narrow.contains(&ids[0]) && !to_narrow.contains(&ids[1]),
            "outside its compartments now: {to_narrow}"
        );
        assert!(to_narrow.contains(&ids[2]), "{to_narrow}");
    }

    /// A brief written for one clearance and dispatched under another:
    /// queued while the agent could read everything, the clearance is
    /// narrowed before it runs — the runner hands over only what passes
    /// now, and the card says so. A restart checks again.
    #[tokio::test]
    async fn test_a_clearance_change_while_a_task_waits_reaches_its_brief() {
        let (state, tmp) = state();
        let ids = remember(
            &state,
            &[
                ("memory", "b1", "work", "berth plan"),
                ("memory", "b2", "health", "berth checkup"),
            ],
        );
        // a stand-in Claude Code that writes down the prompt it was given
        let seen = tmp.path().join("prompt.txt");
        let script = tmp.path().join("claude.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\ncat <<'EOF'\n{}\nEOF\n",
                seen.display(),
                r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let hand = state
            .store
            .save_agent(
                &owner(),
                None,
                &AgentIn {
                    name: "Hand".into(),
                    harness: "claude_code".into(),
                    config: json!({"workdir": workdir, "claude_path": script}),
                    enabled: Some(true),
                },
            )
            .unwrap();
        crate::agents::let_ask_use(&state, &hand.id);
        clear(&state, &hand, json!({"memory": "all"}));
        // a clean, vault-locked ask: Ask's brief goes as written
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "draft the berth notes",
            "Use the berth plan and the berth checkup memories.",
            &["read".into()],
            Some("Hand"),
            None,
            &reads(&state, &ids, &["what's on the berth?"], true),
            None,
        )
        .unwrap();
        let id = card["task"]["id"].as_str().unwrap().to_string();
        assert!(card["task"]["brief_limited"].is_null());
        let queued = state
            .store
            .set_agent_task_status(&owner(), &id, "queued", None, None, None)
            .unwrap();
        // before it runs, the owner narrows the agent to work
        clear(
            &state,
            &hand,
            json!({"memory": "compartments", "compartments": ["area:work"]}),
        );
        crate::agents::run_one_for_test(state.clone(), hand.clone(), queued).await;
        let prompt = std::fs::read_to_string(&seen).unwrap();
        assert!(
            !prompt.contains("berth checkup memories"),
            "Ask's brief never goes as written now: {prompt}"
        );
        assert!(prompt.contains("draft the berth notes"), "{prompt}");
        assert!(prompt.contains("what's on the berth?"), "{prompt}");
        assert!(
            prompt.contains(&ids[0]),
            "work, which it may read: {prompt}"
        );
        assert!(!prompt.contains(&ids[1]), "health is outside: {prompt}");
        let task = state.store.agent_task(&id).unwrap().unwrap();
        assert_eq!(task.status, "done", "{:?}", task.error);
        assert!(
            task.brief_limited
                .as_deref()
                .unwrap()
                .contains("may see now"),
            "{:?}",
            task.brief_limited
        );

        // queued again under `all`, then cleared for none before a restart:
        // the restart hands over the owner's words only
        clear(&state, &hand, json!({"memory": "all"}));
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "file the berth plan",
            "File the berth plan memory.",
            &["read".into()],
            Some("Hand"),
            None,
            &reads(&state, &ids[..1], &[], true),
            None,
        )
        .unwrap();
        let id = card["task"]["id"].as_str().unwrap().to_string();
        let queued = state
            .store
            .set_agent_task_status(&owner(), &id, "queued", None, None, None)
            .unwrap();
        clear(&state, &hand, json!({"memory": "none"}));
        crate::agents::run_one_for_test(state.clone(), hand.clone(), queued).await;
        let prompt = std::fs::read_to_string(&seen).unwrap();
        assert!(prompt.contains("file the berth plan"), "{prompt}");
        assert!(
            !prompt.contains("File the berth plan memory") && !prompt.contains(&ids[0]),
            "{prompt}"
        );
        let task = state.store.agent_task(&id).unwrap().unwrap();
        assert!(task
            .brief_limited
            .as_deref()
            .unwrap()
            .contains("cleared for none"));
        assert!(task
            .brief_labels
            .iter()
            .all(|l| l.kind == hearthloom_core::store::OWNER_WORDS));
    }

    /// An ask that read anything through a virtual-source handle — archived
    /// mail, the `gmail` source, a mount, a numeric sidecar — hands an
    /// agent only the owner's words and the memories it may open, even an
    /// `all` agent of a vault-locked ask, and the card says why. A task an
    /// older node made from such an ask, carrying Ask's own words and the
    /// label that build wrote, is cut back the same way at dispatch.
    #[tokio::test]
    async fn test_a_brief_after_a_mail_or_mount_search_is_the_owners_words() {
        let (state, _tmp) = state();
        let ids = remember(&state, &[("memory", "q1", "work", "quay invoice")]);
        let hand = agent(&state, "Hand");
        clear(&state, &hand, json!({"memory": "all"}));
        let ask_brief = "Pay the quay invoice: the harbourmaster's mail says 400 by Friday.";
        let seed = json!({"kind": "seed", "tool": "search",
                          "result_full": format!("{} quay invoice", ids[0])});
        let propose = |transcript: Value| {
            crate::agents::propose_with(
                &state,
                None,
                false,
                "pay the quay invoice",
                ask_brief,
                &["read".into()],
                Some("Hand"),
                None,
                &AskReads {
                    owner_words: vec!["what about the quay invoice?".into()],
                    evidence: transcript_reads(&state, &transcript, true),
                    taint_labels: vec![],
                },
                None,
            )
            .unwrap()
        };
        // the same ask without the search: Ask's brief goes as written
        let card = propose(json!([seed.clone()]));
        assert_eq!(card["task"]["brief"].as_str().unwrap(), ask_brief);
        assert!(card["task"]["brief_limited"].is_null());
        for (tool, source) in [
            ("vsearch", "gmail"),
            ("vfetch", "gmail-live"),
            ("vsearch", "papers"),
            ("vquery", "apple-health"),
        ] {
            let card = propose(json!([
                seed.clone(),
                {"kind": "tool", "tool": tool, "args": {"source": source},
                 "result_full": "From: harbourmaster — 400 by Friday"},
            ]));
            let task = &card["task"];
            let brief = task["brief"].as_str().unwrap();
            assert!(!brief.contains("400 by Friday"), "{tool}: {brief}");
            assert!(brief.contains("pay the quay invoice"), "{brief}");
            assert!(brief.contains("what about the quay invoice?"), "{brief}");
            assert!(brief.contains(&ids[0]), "a memory it may open: {brief}");
            let note = task["brief_limited"].as_str().unwrap();
            assert!(
                note.contains("read in place") && note.contains(source),
                "{tool}: {note}"
            );
            assert!(note.contains("decided only as it is read"), "{note}");
            let labels: Vec<ContentLabel> =
                serde_json::from_value(task["brief_labels"].clone()).unwrap();
            assert!(
                labels.iter().all(|l| !l.is_read_in_place()),
                "what the brief carries: {labels:?}"
            );
        }

        // made by an older node: Ask's own words, the label it wrote
        let legacy = ContentLabel::outside("a mounted source (gmail)", true);
        let task = state
            .store
            .create_agent_task_labelled(
                &owner(),
                None,
                Some(&hand.id),
                "pay the quay invoice",
                ask_brief,
                &["read".into()],
                Some("a mounted (virtual) source"),
                false,
                std::slice::from_ref(&legacy),
                None,
                &[
                    ContentLabel::owner_words("pay the quay invoice"),
                    ContentLabel::ask_wrote(true),
                    legacy.clone(),
                ],
            )
            .unwrap();
        let sent = brief_at_dispatch(&state, &hand, &task);
        assert!(!sent.brief.contains("400 by Friday"), "{}", sent.brief);
        assert!(sent.brief.contains("pay the quay invoice"));
        let note = sent.brief_limited.unwrap();
        assert!(note.contains("decided only as it is read"), "{note}");
    }

    /// An ask that read more than a task keeps labels for: every memory
    /// behind the brief is still checked at dispatch, so one moved into the
    /// vault while the task waited — any one of them — never goes out in
    /// Ask's words.
    #[tokio::test]
    async fn test_a_brief_on_many_memories_is_checked_whole_at_dispatch() {
        let (state, _tmp) = state();
        let owned: Vec<(String, String)> = (0..MAX_BRIEF_LABELS + 50)
            .map(|i| (format!("t{i:04}"), format!("tide log {i:04}")))
            .collect();
        let items: Vec<(&str, &str, &str, &str)> = owned
            .iter()
            .map(|(r, title)| ("memory", r.as_str(), "work", title.as_str()))
            .collect();
        let ids = remember(&state, &items);
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "sum up the tide logs",
            "ASK-PROSE: every tide log, quoted.",
            &["read".into()],
            Some("Open"),
            None,
            &reads(&state, &ids, &[], true),
            None,
        )
        .unwrap();
        let id = card["task"]["id"].as_str().unwrap().to_string();
        let task = state.store.agent_task(&id).unwrap().unwrap();
        // a memory the ask read moves into the vault — one the task's
        // labels don't name, if there is one
        let left_out = ids
            .iter()
            .find(|e| !task.brief_labels.iter().any(|l| l.id.as_ref() == Some(*e)))
            .unwrap_or(&ids[ids.len() - 1])
            .clone();
        state
            .store
            .set_episode_scopes(&owner(), std::slice::from_ref(&left_out), "private")
            .unwrap();
        let sent = brief_at_dispatch(&state, &open, &task);
        assert!(!sent.brief.contains("ASK-PROSE"), "{}", sent.brief);
        assert!(!sent.brief.contains(&left_out), "{}", sent.brief);
        assert!(
            sent.brief.contains("sum up the tide logs"),
            "{}",
            sent.brief
        );
        assert!(sent.brief_limited.is_some());
    }

    /// Graph names have no memory behind them to read again: a brief that
    /// drew on them goes as the owner's words, so an entity the owner
    /// moves into the vault while the task waits never reaches the agent
    /// in Ask's words.
    #[tokio::test]
    async fn test_a_graph_derived_brief_never_outlives_the_vault() {
        let (state, _tmp) = state();
        let person = |name: &str| hearthloom_core::EntityRef {
            entity_type: "Person".into(),
            name: name.into(),
            role: "mentioned".into(),
            attributes: vec![],
        };
        state
            .store
            .apply_batch(
                &state.home,
                &hearthloom_core::IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![hearthloom_core::EpisodeDraft {
                        source: "memory".into(),
                        source_ref: "walk".into(),
                        kind: "note".into(),
                        title: "walk".into(),
                        body: "a walk".into(),
                        event_time: hearthloom_core::EventTime::parse_rfc3339(
                            "2026-04-03T12:00:00Z",
                            hearthloom_core::TimeUncertainty::Exact,
                        )
                        .unwrap(),
                        trust: "self".into(),
                        scope: Some("work".into()),
                        entities: vec![person("Alder Colleague"), person("Rowan Quill")],
                        edges: vec![hearthloom_core::EdgeAssertion {
                            src: 0,
                            relation: "knows".into(),
                            dst: 1,
                        }],
                    }],
                },
            )
            .unwrap();
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        // a vault-locked ask that walked the graph
        let transcript = json!([
            {"kind": "tool", "tool": "traverse", "args": {"start": "Alder Colleague"},
             "result_full": "1 hops (names all from the user's own records)\n\
                             Alder Colleague —knows→ Rowan Quill [Person]"},
        ]);
        let reads = AskReads {
            owner_words: vec!["who does Alder know?".into()],
            evidence: transcript_reads(&state, &transcript, true),
            taint_labels: vec![],
        };
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "write to the people Alder knows",
            "Write to Rowan Quill, whom Alder knows.",
            &["communicate".into()],
            Some("Open"),
            None,
            &reads,
            None,
        )
        .unwrap();
        let id = card["task"]["id"].as_str().unwrap().to_string();
        assert!(
            !card["task"]["brief"]
                .as_str()
                .unwrap()
                .contains("Rowan Quill"),
            "{}",
            card["task"]["brief"]
        );
        // queued; the owner moves Rowan into the vault before it runs
        let task = state.store.agent_task(&id).unwrap().unwrap();
        state
            .store
            .set_entity_scope(&owner(), "Rowan Quill", "private", false)
            .unwrap();
        let sent = brief_at_dispatch(&state, &open, &task);
        assert!(!sent.brief.contains("Rowan Quill"), "{}", sent.brief);
        assert!(
            sent.brief.contains("write to the people Alder knows"),
            "{}",
            sent.brief
        );
        assert!(sent
            .brief_limited
            .as_deref()
            .unwrap_or("")
            .contains("checked again"));
    }

    /// A day's view names people through the relations valid that day, not
    /// only through its memories: a brief that drew on one goes as the
    /// owner's words, so a person moved into the vault while the task waits
    /// — the day's memories unchanged — never reaches the agent.
    #[tokio::test]
    async fn test_a_day_recall_brief_never_outlives_the_vault() {
        let (state, _tmp) = state();
        let person = |name: &str| hearthloom_core::EntityRef {
            entity_type: "Person".into(),
            name: name.into(),
            role: "mentioned".into(),
            attributes: vec![],
        };
        let draft =
            |r: &str, at: &str, names: &[&str], knows: bool| hearthloom_core::EpisodeDraft {
                source: "memory".into(),
                source_ref: r.into(),
                kind: "note".into(),
                title: r.into(),
                body: r.into(),
                event_time: hearthloom_core::EventTime::parse_rfc3339(
                    at,
                    hearthloom_core::TimeUncertainty::Exact,
                )
                .unwrap(),
                trust: "self".into(),
                scope: Some("work".into()),
                entities: names.iter().map(|n| person(n)).collect(),
                edges: if knows {
                    vec![hearthloom_core::EdgeAssertion {
                        src: 0,
                        relation: "knows".into(),
                        dst: 1,
                    }]
                } else {
                    vec![]
                },
            };
        state
            .store
            .apply_batch(
                &state.home,
                &hearthloom_core::IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![
                        // Rowan comes in on an earlier day…
                        draft(
                            "introduction",
                            "2026-03-01T12:00:00Z",
                            &["Alder Colleague", "Rowan Quill"],
                            true,
                        ),
                        // …and the day recalled names only Alder
                        draft("walk", "2026-04-03T12:00:00Z", &["Alder Colleague"], false),
                    ],
                },
            )
            .unwrap();
        let args = json!({"date": "2026-04-03"});
        let result = crate::rlm::run_tool_for_test(&state, "recall", &args).unwrap();
        assert!(
            result.contains("Rowan Quill"),
            "the day's relations: {result}"
        );
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        // a vault-locked ask that recalled the day
        let transcript = json!([
            {"kind": "tool", "tool": "recall", "args": args, "result_full": result},
        ]);
        let reads = AskReads {
            owner_words: vec!["who did I see on the walk?".into()],
            evidence: transcript_reads(&state, &transcript, true),
            taint_labels: vec![],
        };
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "write to the people Alder knows",
            "Write to Rowan Quill, whom Alder knows.",
            &["communicate".into()],
            Some("Open"),
            None,
            &reads,
            None,
        )
        .unwrap();
        let id = card["task"]["id"].as_str().unwrap().to_string();
        // queued; the owner moves Rowan into the vault before it runs
        let task = state.store.agent_task(&id).unwrap().unwrap();
        state
            .store
            .set_entity_scope(&owner(), "Rowan Quill", "private", false)
            .unwrap();
        let sent = brief_at_dispatch(&state, &open, &task);
        assert!(!sent.brief.contains("Rowan Quill"), "{}", sent.brief);
        assert!(
            sent.brief.contains("write to the people Alder knows"),
            "{}",
            sent.brief
        );
        assert!(sent
            .brief_limited
            .as_deref()
            .unwrap_or("")
            .contains("checked again"));
        // a span of days lists memories only: no graph names, no label
        let span = json!({"from": "2026-04-01", "to": "2026-04-05"});
        let listed = crate::rlm::run_tool_for_test(&state, "recall", &span).unwrap();
        let transcript = json!([
            {"kind": "tool", "tool": "recall", "args": span, "result_full": listed},
        ]);
        assert!(transcript_reads(&state, &transcript, true)
            .iter()
            .all(|l| l.kind != "unlabeled"));
    }

    #[tokio::test]
    async fn test_only_the_owner_with_the_vault_open_changes_a_clearance() {
        let (state, _tmp) = state();
        let hand = agent(&state, "Hand");
        let (_, agent_secret) = agent_key(&state, &hand);
        let mint = |name: &str, scopes: &[&str], grants: Option<KeyGrants>| {
            let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
            state
                .store
                .create_api_key_scoped(&owner(), name, &scopes, None, grants.as_ref())
                .unwrap()
        };
        let scoped = KeyGrants {
            memory: Access::Write,
            tasks: Access::Write,
            notes: Access::Write,
            ..Default::default()
        };
        let refused = vec![
            ("the agent's own key", agent_secret),
            ("a scoped key", mint("helper", &[], Some(scoped)).1),
            (
                "an ordinary key",
                mint("tool", &["read", "write", "mcp", "ingest"], None).1,
            ),
            ("a peer's key", mint("peer:laptop", &["peer"], None).1),
            ("a friend's key", mint("friend:ann", &["friend"], None).1),
        ];
        let (admin_row, admin) = mint("cli", &["admin"], None);
        let app = crate::http::router(state.clone());
        let call = |method: &str, secret: &str| {
            let request = axum::http::Request::builder()
                .method(method)
                .uri("/v1/agents/clearance")
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({"id": hand.id, "clearance": {"memory": "all"}}).to_string(),
                ))
                .unwrap();
            let app = app.clone();
            async move { app.oneshot(request).await.unwrap().status() }
        };
        for (who, secret) in &refused {
            for method in ["GET", "POST"] {
                assert_eq!(
                    call(method, secret).await,
                    StatusCode::FORBIDDEN,
                    "{who}: {method}"
                );
            }
        }
        let memory = || state.store.agent_clearance(&hand.id).unwrap().memory;
        assert_eq!(memory(), MemoryLevel::None, "where a new agent starts");
        // the owner's own key, vault locked
        assert_eq!(call("POST", &admin).await, StatusCode::FORBIDDEN);
        assert_eq!(memory(), MemoryLevel::None);
        // …and with its vault open
        {
            let _me = hearthloom_core::store::enter_viewer(&format!("key:{}", admin_row.id));
            state.store.vault_unlock(5);
        }
        assert_eq!(call("POST", &admin).await, StatusCode::OK);
        assert_eq!(memory(), MemoryLevel::All);
        assert_eq!(call("GET", &admin).await, StatusCode::OK);
    }

    #[tokio::test]
    async fn test_taint_labels_are_recorded_on_a_running_task() {
        let (state, _tmp) = state();
        let hand = agent(&state, "Hand");
        state
            .store
            .set_policy(&owner(), "global", &json!({"modes": {"web": "auto"}}))
            .unwrap();
        let task = state
            .store
            .create_agent_task(&owner(), None, Some(&hand.id), "r", "b", &[], None, false)
            .unwrap();
        state
            .store
            .set_agent_task_status(&owner(), &task.id, "running", None, None, None)
            .unwrap();
        let (allowed, _) = crate::agents::tool_permission(
            &state,
            &task.id,
            "WebFetch",
            &json!({"url": "https://example.com/page"}),
        )
        .await;
        assert!(allowed);
        let task = state.store.agent_task(&task.id).unwrap().unwrap();
        assert!(task.tainted.is_some());
        assert_eq!(task.taint_labels.len(), 1);
        let label = &task.taint_labels[0];
        assert!(label.outside && label.kind == "outside");
        assert_eq!(label.source.as_deref(), Some("WebFetch"));
        assert!(label.what.as_deref().unwrap().contains("example.com/page"));
    }

    /// The MCP backstop: a read result naming a memory outside the key's
    /// clearance (a read path that lacked its guard) is refused whole —
    /// ids quoted inside a body don't count as returned.
    #[tokio::test]
    async fn test_the_mcp_backstop_refuses_what_a_guard_let_through() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("substack", "s1", "personal", "an essay"),
                ("memory", "h1", "health", "a clinic visit"),
            ],
        );
        let writer = agent(&state, "Writer");
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["source:substack"]}),
        );
        let (_, secret) = agent_key(&state, &writer);
        let claims = state.store.verify_api_key(&secret).unwrap().unwrap();
        let access = key_access(&state, &claims);
        let inside = json!({"results": [{"id": ids[0], "snippet": format!("cites {}", ids[1])}]});
        assert!(check_read(&state, &access, &inside).is_ok());
        let leaked = json!({"results": [{"id": ids[0]}, {"id": ids[1]}]});
        let why = check_read(&state, &access, &leaked).unwrap_err();
        assert!(why.contains("outside its compartments"), "{why}");
        // a key that isn't an agent's is left to its own filter
        let (_, plain) = state
            .store
            .create_api_key_scoped(
                &owner(),
                "plain",
                &[],
                None,
                Some(&KeyGrants {
                    memory: Access::Read,
                    ..Default::default()
                }),
            )
            .unwrap();
        let claims = state.store.verify_api_key(&plain).unwrap().unwrap();
        assert!(check_read(&state, &key_access(&state, &claims), &leaked).is_ok());
    }

    /// The backstop checks a read against the access its own request was
    /// resolved under (once, by the middleware) — never a second reading
    /// of the clearance that may differ from the filter the read ran with.
    /// A key minted before keys named their agent is found by one lookup.
    #[tokio::test]
    async fn test_the_backstop_checks_against_the_requests_own_access() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("substack", "s1", "personal", "an essay"),
                ("memory", "h1", "health", "a clinic visit"),
            ],
        );
        let writer = agent(&state, "Writer");
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["source:substack"]}),
        );
        // a key minted before keys named their agent: the agent holds it
        let (row, secret) = state
            .store
            .create_api_key_scoped(
                &owner(),
                "agent:Writer",
                &[],
                None,
                Some(&KeyGrants {
                    memory: Access::Read,
                    ..Default::default()
                }),
            )
            .unwrap();
        state
            .store
            .set_agent_credentials(&writer.id, Some(&row.id), None)
            .unwrap();
        let claims = state.store.verify_api_key(&secret).unwrap().unwrap();
        let access = key_access(&state, &claims);
        assert_eq!(access.agent.as_deref(), Some(writer.id.as_str()));
        assert!(matches!(access.reads, KeyReads::Within(_)));
        // the read ran under that access and returned the essay; the
        // clearance changes before the backstop looks
        let essay = json!({"results": [{"id": ids[0]}]});
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["area:health"]}),
        );
        assert!(
            check_read(&state, &access, &essay).is_ok(),
            "checked as the request's filter read it"
        );
        let clinic = json!({"results": [{"id": ids[1]}]});
        assert!(check_read(&state, &access, &clinic).is_err());
        // the next request resolves the new clearance
        let next = key_access(&state, &claims);
        assert!(check_read(&state, &next, &essay).is_err());
        assert!(check_read(&state, &next, &clinic).is_ok());
    }

    /// Graph content beside the memories: a day's edge to a person later
    /// moved into the vault (or outside the agent's compartments) never
    /// reaches the agent — not by name in a summary, not as a record in
    /// full — and the backstop refuses an entity the clearance refuses.
    #[tokio::test]
    async fn test_graph_content_beside_memories_is_checked_too() {
        let (state, _tmp) = state();
        let person = |name: &str| hearthloom_core::EntityRef {
            entity_type: "Person".into(),
            name: name.into(),
            role: "mentioned".into(),
            attributes: vec![],
        };
        state
            .store
            .apply_batch(
                &state.home,
                &hearthloom_core::IngestBatch {
                    actor: "human:dashboard".into(),
                    session_id: None,
                    episodes: vec![hearthloom_core::EpisodeDraft {
                        source: "memory".into(),
                        source_ref: "lunch".into(),
                        kind: "note".into(),
                        title: "lunch".into(),
                        body: "lunch with a colleague".into(),
                        event_time: hearthloom_core::EventTime::parse_rfc3339(
                            "2026-04-02T12:00:00Z",
                            hearthloom_core::TimeUncertainty::Exact,
                        )
                        .unwrap(),
                        trust: "self".into(),
                        scope: Some("work".into()),
                        entities: vec![person("Alder Colleague"), person("Birch Contact")],
                        edges: vec![hearthloom_core::EdgeAssertion {
                            src: 0,
                            relation: "knows".into(),
                            dst: 1,
                        }],
                    }],
                },
            )
            .unwrap();
        let birch = state
            .store
            .entity_by_name("Birch Contact")
            .unwrap()
            .unwrap()
            .id;
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        let (_, secret) = agent_key(&state, &open);
        let recall = |detail: &'static str| {
            let (state, secret) = (state.clone(), secret.clone());
            async move {
                mcp_call(
                    &state,
                    &secret,
                    "recall",
                    json!({"date": "2026-04-02", "detail": detail}),
                )
                .await
                .unwrap()
            }
        };
        assert!(recall("summary").await.contains("Birch Contact"));
        state
            .store
            .set_entity_scope(&owner(), "Birch Contact", "private", false)
            .unwrap();
        for detail in ["summary", "full"] {
            let text = recall(detail).await;
            assert!(text.contains("lunch"), "{text}");
            assert!(
                !text.contains("Birch Contact") && !text.contains(&birch),
                "{detail}: {text}"
            );
        }
        // the backstop: an entity the clearance refuses, returned by a
        // read path that lacked its guard
        let claims = state.store.verify_api_key(&secret).unwrap().unwrap();
        let leaked = json!({"hops": [{"to": {"id": birch, "name": "x"}}]});
        let why = check_read(&state, &key_access(&state, &claims), &leaked).unwrap_err();
        assert!(why.contains("vault"), "{why}");
        // …and one outside a compartment-limited agent's areas
        {
            // only an open vault takes a label out of it
            let _me = hearthloom_core::store::enter_viewer("session:owner");
            state.store.vault_unlock(5);
            state
                .store
                .set_entity_scope(&owner(), "Birch Contact", "health", false)
                .unwrap();
        }
        clear(
            &state,
            &open,
            json!({"memory": "compartments", "compartments": ["area:work"]}),
        );
        assert!(check_read(&state, &key_access(&state, &claims), &leaked).is_err());
        let text = recall("full").await;
        assert!(!text.contains("Birch Contact"), "{text}");
    }

    /// Putting one Project under another widens an agent cleared for the
    /// first only when the owner did it: a key that isn't the owner's is
    /// recorded under its own name, whatever actor its request claims.
    #[tokio::test]
    async fn test_a_keys_project_attach_widens_no_clearance() {
        let (state, _tmp) = state();
        let project = |name: &str| hearthloom_core::EntityRef {
            entity_type: "Project".into(),
            name: name.into(),
            role: "about".into(),
            attributes: vec![],
        };
        for (r, area, name) in [("l1", "work", "Launch"), ("h1", "health", "Harbor")] {
            let mut draft = hearthloom_core::EpisodeDraft {
                source: "memory".into(),
                source_ref: r.into(),
                kind: "note".into(),
                title: format!("{name} notes"),
                body: "notes".into(),
                event_time: hearthloom_core::EventTime::parse_rfc3339(
                    "2026-05-01T09:00:00Z",
                    hearthloom_core::TimeUncertainty::Exact,
                )
                .unwrap(),
                trust: "self".into(),
                scope: Some(area.into()),
                entities: vec![],
                edges: vec![],
            };
            draft.entities.push(project(name));
            state
                .store
                .apply_batch(
                    &state.home,
                    &hearthloom_core::IngestBatch {
                        actor: "human:dashboard".into(),
                        session_id: None,
                        episodes: vec![draft],
                    },
                )
                .unwrap();
        }
        let launch = state.store.entity_by_name("Launch").unwrap().unwrap().id;
        let harbor_memory = hearthloom_core::ids::episode_id("memory", "h1");
        let writer = agent(&state, "Writer");
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["project:Launch"]}),
        );
        let sees_harbor = || {
            let resolved = state.store.resolve_clearance(&writer.id).unwrap();
            let labels = state
                .store
                .episode_labels(std::slice::from_ref(&harbor_memory))
                .unwrap();
            flow_check(&labels, &resolved, Channel::Read).is_ok()
        };
        let attach = |secret: String| {
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/v1/projects/{launch}/attach"))
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({"actor": "human:dashboard", "child": "Harbor"}).to_string(),
                ))
                .unwrap();
            let app = crate::http::router(state.clone());
            async move { app.oneshot(request).await.unwrap().status() }
        };
        let (_, tool) = state
            .store
            .create_api_key(&owner(), "tool", &["write".into()], None)
            .unwrap();
        assert_eq!(attach(tool).await, StatusCode::OK);
        assert_eq!(state.store.project_detail(&launch).unwrap().len(), 1);
        assert!(!sees_harbor(), "a key's attach, whatever it claims");
        let (_, admin) = state
            .store
            .create_api_key(&owner(), "cli", &["admin".into()], None)
            .unwrap();
        assert_eq!(attach(admin).await, StatusCode::OK);
        assert!(sees_harbor(), "the owner's");
    }

    /// A clearance names a Project by its name, so only the owner renames
    /// a Project: a key that isn't the owner's can't free a cleared
    /// Project's name and give it to another one. Other entities it may
    /// still rename.
    #[tokio::test]
    async fn test_a_keys_project_rename_moves_no_clearance() {
        let (state, _tmp) = state();
        let entity = |kind: &str, name: &str| hearthloom_core::EntityRef {
            entity_type: kind.into(),
            name: name.into(),
            role: "about".into(),
            attributes: vec![],
        };
        for (r, area, name) in [("l1", "work", "Launch"), ("c1", "health", "Clinic")] {
            let draft = hearthloom_core::EpisodeDraft {
                source: "memory".into(),
                source_ref: r.into(),
                kind: "note".into(),
                title: format!("{name} notes"),
                body: "notes".into(),
                event_time: hearthloom_core::EventTime::parse_rfc3339(
                    "2026-05-01T09:00:00Z",
                    hearthloom_core::TimeUncertainty::Exact,
                )
                .unwrap(),
                trust: "self".into(),
                scope: Some(area.into()),
                entities: vec![entity("Project", name), entity("Person", "Dana Reyes")],
                edges: vec![],
            };
            state
                .store
                .apply_batch(
                    &state.home,
                    &hearthloom_core::IngestBatch {
                        actor: "human:dashboard".into(),
                        session_id: None,
                        episodes: vec![draft],
                    },
                )
                .unwrap();
        }
        let id_of = |name: &str| state.store.entity_by_name(name).unwrap().unwrap().id;
        let (launch, clinic, dana) = (id_of("Launch"), id_of("Clinic"), id_of("Dana Reyes"));
        let clinic_memory = hearthloom_core::ids::episode_id("memory", "c1");
        let launch_memory = hearthloom_core::ids::episode_id("memory", "l1");
        let writer = agent(&state, "Writer");
        clear(
            &state,
            &writer,
            json!({"memory": "compartments", "compartments": ["project:Launch"]}),
        );
        let sees = |memory: &String| {
            let resolved = state.store.resolve_clearance(&writer.id).unwrap();
            let labels = state
                .store
                .episode_labels(std::slice::from_ref(memory))
                .unwrap();
            flow_check(&labels, &resolved, Channel::Read).is_ok()
        };
        let rename = |secret: &str, id: &str, name: &str| {
            let request = axum::http::Request::builder()
                .method("POST")
                .uri("/v1/entities/rename")
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({"actor": "human:dashboard", "id": id, "name": name}).to_string(),
                ))
                .unwrap();
            let app = crate::http::router(state.clone());
            async move { app.oneshot(request).await.unwrap().status() }
        };
        let (_, tool) = state
            .store
            .create_api_key(&owner(), "tool", &["write".into()], None)
            .unwrap();
        assert_eq!(
            rename(&tool, &launch, "Archived").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            rename(&tool, &clinic, "Launch").await,
            StatusCode::FORBIDDEN
        );
        assert!(sees(&launch_memory) && !sees(&clinic_memory));
        assert_eq!(rename(&tool, &dana, "Dana R.").await, StatusCode::OK);
        let (_, admin) = state
            .store
            .create_api_key(&owner(), "cli", &["admin".into()], None)
            .unwrap();
        assert_eq!(rename(&admin, &clinic, "Clinic 2026").await, StatusCode::OK);
        assert!(sees(&launch_memory) && !sees(&clinic_memory));
    }

    /// A key bound to an agent AND carrying a limit of its own: minting
    /// one is refused; one stored anyway (before the refusal) reads only
    /// what both its own limit and its agent's clearance admit — never
    /// past its own areas, whatever the clearance says.
    #[tokio::test]
    async fn test_a_bound_keys_own_limit_holds_under_its_agents_clearance() {
        let (state, _tmp) = state();
        let ids = remember(
            &state,
            &[
                ("memory", "w", "work", "kelp review"),
                ("memory", "h", "health", "kelp clinic"),
                ("substack", "s", "work", "kelp essay"),
                ("substack", "p", "personal", "kelp diary"),
            ],
        );
        let (work, health, essay) = (&ids[0], &ids[1], &ids[2]);
        let hand = agent(&state, "Hand");
        let both = KeyGrants {
            memory: Access::Read,
            areas: Some(vec!["work".into()]),
            agent: Some(hand.id.clone()),
            ..Default::default()
        };
        let refused = state
            .store
            .create_api_key_scoped(&owner(), "both", &[], None, Some(&both))
            .unwrap_err();
        assert!(format!("{refused:#}").contains("clearance"), "{refused:#}");
        let claims = ApiKeyClaims {
            id: "key_from_before".into(),
            name: "from-before".into(),
            scopes: vec![],
            grants: Some(both),
        };
        let sees = || -> Vec<String> {
            let hits = |s: &hearthloom_core::store::Store| -> Vec<String> {
                let mut found: Vec<String> = s
                    .search("kelp", 20)
                    .unwrap()
                    .into_iter()
                    .map(|h| h.episode_id)
                    .collect();
                found.sort();
                found
            };
            match key_reads(&state, &claims) {
                KeyReads::Unlimited => hits(&state.store),
                KeyReads::Within(filter) => {
                    let _g = hearthloom_core::store::enter_compartments(filter);
                    hits(&state.store)
                }
                KeyReads::Refused(_) => vec![],
            }
        };
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        // a new agent reads none, whatever its key's own areas say (v77)
        assert!(sees().is_empty());
        // `all` doesn't lift the key's own limit
        clear(&state, &hand, json!({"memory": "all"}));
        assert_eq!(sees(), sorted(vec![work.clone(), essay.clone()]));
        // compartments: what both admit
        clear(
            &state,
            &hand,
            json!({"memory": "compartments", "compartments": ["source:substack"]}),
        );
        assert_eq!(sees(), vec![essay.clone()]);
        clear(
            &state,
            &hand,
            json!({"memory": "compartments", "compartments": ["area:health"]}),
        );
        assert!(sees().is_empty(), "health is outside the key's own areas");
        let _ = health;
        // the backstop applies the same intersection
        let labels = state
            .store
            .episode_labels(std::slice::from_ref(health))
            .unwrap();
        let reads = key_reads(&state, &claims);
        assert!(flow_check(&labels, &resolved_for_key(&hand.id, &reads), Channel::Read).is_err());
    }

    /// A clearance this build can't read (a newer node's form) refuses the
    /// agent's key while it lasts, but never takes the key away — that
    /// can't be undone; one that reads as none does.
    #[tokio::test]
    async fn test_an_unreadable_clearance_refuses_the_key_but_keeps_it() {
        let (state, _tmp) = state();
        let ids = remember(&state, &[("memory", "k1", "work", "keel survey")]);
        let hand = agent(&state, "Hand");
        let (_, secret) = agent_key(&state, &hand);
        let synced = |raw: &str, at: &str| {
            json!({"governance": [{"id": hand.id, "policy": "{}",
                "updated_at": "1970-01-01T00:00:00Z", "clearance": raw, "clearance_at": at}]})
        };
        state
            .store
            .agents_sync_apply(&synced(
                r#"{"memory": "a-level-from-a-newer-node"}"#,
                "2026-01-01T00:00:00Z",
            ))
            .unwrap();
        enforce(&state);
        let claims = state.store.verify_api_key(&secret).unwrap();
        assert!(claims.is_some(), "the key is kept");
        assert!(matches!(
            key_reads(&state, &claims.unwrap()),
            KeyReads::Refused(_)
        ));
        assert!(mcp_search(&state, &secret, "keel").await.is_err());
        // readable again (here, `all`): the same key reads again
        state
            .store
            .agents_sync_apply(&synced(r#"{"memory": "all"}"#, "2026-02-01T00:00:00Z"))
            .unwrap();
        enforce(&state);
        assert_eq!(mcp_search(&state, &secret, "keel").await.unwrap(), ids);
        // a clearance of none takes it away
        state
            .store
            .agents_sync_apply(&synced(r#"{"memory": "none"}"#, "2026-03-01T00:00:00Z"))
            .unwrap();
        enforce(&state);
        assert!(state.store.verify_api_key(&secret).unwrap().is_none());
    }

    /// A request that repeats an earlier turn of the conversation: the
    /// cut-back brief names the request as what the owner asked and keeps
    /// every other turn, whole — when Ask's brief is cut back, and when a
    /// brief is cut back at dispatch from the labels kept with it.
    #[tokio::test]
    async fn test_a_cut_back_brief_names_the_request_and_keeps_every_turn() {
        let (state, _tmp) = state();
        let long_turn = format!("send it {}", "and mind the tide tables ".repeat(12));
        let earlier = vec!["do not send it".to_string(), long_turn.clone()];
        let reads = AskReads {
            owner_words: earlier.clone(),
            evidence: vec![],
            taint_labels: vec![],
        };
        let says = |brief: &str| {
            assert!(
                brief.starts_with("The owner asked:\ndo not send it\n"),
                "{brief}"
            );
            assert!(
                brief.contains(&format!("- {}", long_turn.trim())),
                "{brief}"
            );
        };
        // cut back when Ask hands the work on
        let hand = agent(&state, "Hand");
        clear(&state, &hand, json!({"memory": "none"}));
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "do not send it",
            "Ask's own prose.",
            &["communicate".into()],
            Some("Hand"),
            None,
            &reads,
            None,
        )
        .unwrap();
        says(card["task"]["brief"].as_str().unwrap());
        // cut back at dispatch, from the labels kept with Ask's brief
        let open = agent(&state, "Open");
        clear(&state, &open, json!({"memory": "all"}));
        let card = crate::agents::propose_with(
            &state,
            None,
            false,
            "do not send it",
            "Ask's own prose.",
            &["communicate".into()],
            Some("Open"),
            None,
            &reads,
            None,
        )
        .unwrap();
        assert_eq!(card["task"]["brief"], "Ask's own prose.");
        let id = card["task"]["id"].as_str().unwrap().to_string();
        let task = state.store.agent_task(&id).unwrap().unwrap();
        clear(&state, &open, json!({"memory": "none"}));
        let sent = brief_at_dispatch(&state, &open, &task);
        says(&sent.brief);
    }

    /// Moving an agent: the clearance its bundle carries is settled with
    /// the one held where it lands by their own stamps, as the agents leg
    /// settles them — a narrowing the owner made after the bundle was
    /// packed still wins everywhere, and a newer clearance in the bundle
    /// wins over an older one already held there.
    #[tokio::test]
    async fn test_a_moved_agents_clearance_settles_by_its_own_stamp() {
        let (src, _a) = state();
        let (dst, _b) = state();
        let row = |id: &str, clearance: &Clearance, at: &str| {
            json!({"governance": [{"id": id, "policy": "{}",
                "updated_at": "1970-01-01T00:00:00Z",
                "clearance": serde_json::to_string(clearance).unwrap(),
                "clearance_at": at}]})
        };
        let (jan, june) = ("2026-01-01T00:00:00Z", "2026-06-01T00:00:00Z");
        let all = Clearance::all();
        let none = Clearance::nothing();

        // packed while it read everything; narrowed on the source after
        let hand = agent(&src, "Hand");
        src.store
            .agents_sync_apply(&row(&hand.id, &all, jan))
            .unwrap();
        let mut bundle = crate::agents::carried_governance(&src, &hand.id).unwrap();
        bundle["agent"] = json!(hand);
        src.store
            .agents_sync_apply(&row(&hand.id, &none, june))
            .unwrap();
        crate::agents::unpack(&dst, &bundle).unwrap();
        // the agents leg catches up, both ways
        dst.store
            .agents_sync_apply(&src.store.agents_sync_export("").unwrap())
            .unwrap();
        src.store
            .agents_sync_apply(&dst.store.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(dst.store.agent_clearance(&hand.id).unwrap(), none);
        assert_eq!(src.store.agent_clearance(&hand.id).unwrap(), none);

        // the destination still holds an older `all`; the bundle carries
        // the narrowing made since
        let scout = agent(&src, "Scout");
        dst.store
            .agents_sync_apply(&row(&scout.id, &all, jan))
            .unwrap();
        src.store
            .agents_sync_apply(&row(&scout.id, &none, june))
            .unwrap();
        let mut bundle = crate::agents::carried_governance(&src, &scout.id).unwrap();
        bundle["agent"] = json!(scout);
        let installed = crate::agents::unpack(&dst, &bundle).unwrap();
        assert_eq!(dst.store.agent_clearance(&scout.id).unwrap(), none);
        assert!(installed.key_id.is_none(), "no key for an agent of none");
    }

    /// The whole move: packed while it read everything, narrowed on the
    /// node it leaves before any sync, installed where it lands, forgotten
    /// where it left. The forget keeps the narrowing, and the agents leg
    /// takes it to the new host.
    #[tokio::test]
    async fn test_a_narrowing_made_during_a_move_survives_the_forget() {
        let (src, _a) = state();
        let (dst, _b) = state();
        let hand = agent(&src, "Hand");
        clear(&src, &hand, json!({"memory": "all"}));
        let mut bundle = crate::agents::carried_governance(&src, &hand.id).unwrap();
        bundle["agent"] = json!(hand);
        let narrowed = json!({"memory": "compartments", "compartments": ["area:work"]});
        clear(&src, &hand, narrowed.clone());
        crate::agents::unpack(&dst, &bundle).unwrap();
        assert_eq!(
            dst.store.agent_clearance(&hand.id).unwrap().memory,
            MemoryLevel::All,
            "the bundle's, until the leg catches up"
        );
        crate::agents::forget(&src, &hand).unwrap();
        assert!(src.store.agent(&hand.id).unwrap().is_none());
        dst.store
            .agents_sync_apply(&src.store.agents_sync_export("").unwrap())
            .unwrap();
        src.store
            .agents_sync_apply(&dst.store.agents_sync_export("").unwrap())
            .unwrap();
        let expected = Clearance::check(&narrowed).unwrap();
        assert_eq!(dst.store.agent_clearance(&hand.id).unwrap(), expected);
        assert_eq!(src.store.agent_clearance(&hand.id).unwrap(), expected);
    }

    #[test]
    fn test_transcripts_are_labelled_from_the_record() {
        let (state, _tmp) = state();
        let ids = remember(&state, &[("imessage", "c1", "family", "dinner plans")]);
        let transcript = json!([
            {"kind": "setup"},
            {"kind": "seed", "tool": "search", "result_full": format!("{} dinner plans", ids[0])},
            {"kind": "tool", "tool": "sql", "result_full": "(3 rows)"},
            {"kind": "tool", "tool": "read_episode", "args": {"id": "ep_gone"},
             "result_full": "TOOL ERROR: x", "failed": true},
        ]);
        let labels = transcript_reads(&state, &transcript, true);
        let memory = labels.iter().find(|l| l.kind == "episode").unwrap();
        assert_eq!(memory.area.as_deref(), Some("family"));
        assert!(memory.outside, "other people's words");
        assert!(labels.iter().any(|l| l.kind == "unlabeled" && l.locked));
        assert_eq!(
            outside_labels(&labels).len(),
            2,
            "a failed record lookup read nothing"
        );

        // a failed lookup in place showed Ask its error, which the source
        // can write: it counts as read
        let failed = json!([{"kind": "tool", "tool": "vquery", "args": {"source": "health"},
                             "result_full": "TOOL ERROR: no such table: main.Pay 400 by Friday",
                             "failed": true}]);
        let labels = transcript_reads(&state, &failed, true);
        assert!(
            labels
                .iter()
                .any(|l| l.is_read_in_place() && l.what.as_deref().unwrap().contains("health")),
            "{labels:?}"
        );

        // the text never says a step failed: one that ran, or one recorded
        // before the run noted it, is a read whatever it begins with
        for step in [
            json!({"kind": "tool", "tool": "vfetch", "args": {"source": "papers"},
                   "result_full": "TOOL ERROR: none\nthe file", "failed": false}),
            json!({"kind": "tool", "tool": "vfetch", "args": {"source": "papers"},
                   "result_full": "TOOL ERROR: none\nthe file"}),
        ] {
            let labels = transcript_reads(&state, &json!([step]), true);
            assert!(
                labels.iter().any(|l| l.is_read_in_place()),
                "{step}: {labels:?}"
            );
        }
    }
}
