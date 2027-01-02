//! WHAT AN AGENT KEEPS IN MIND (v91): what it is for, and what the owner told
//! it (core store/guidance.rs). It stands in front of every job the agent
//! runs, whatever asked for the job and whatever program runs it.
//!
//! - READ AT THE START of each run and never kept with the job: what the
//!   owner said while a job waited counts for it, and what was taken back
//!   doesn't. The job keeps how much there was (`AgentTaskRow.told`).
//! - THE OWNER'S OWN WORDS, so they need no label and no check of the flow.
//!   Nothing else may be put in this section, and nothing a brief quotes can
//!   pass for it.
//! - IT GRANTS NOTHING, and says so: what an agent may read or do is decided
//!   without it.
//! - THE OWNER WITH THE VAULT OPEN, for all of it, as for a standing order:
//!   on a node without a login a program on this computer is taken for the
//!   owner, and an agent's own shell could otherwise give itself, or another
//!   agent, lasting orders.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use hearthloom_core::store::{
    Actor, AgentRow, AgentTaskRow, Guidance, NewGuidance, Told, GUIDANCE_ALL_CHARS, GUIDANCE_CHARS,
    PRESET_PROCEDURE,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{agent_by_id_or_name, agents_vault_open, require_owner, ApiError, AuthInfo};
use crate::AppState;

/// The roles flag a node publishes when it puts what the owner told an agent
/// in front of its runs: an older host keeps none of it until it is updated,
/// and then gets all of it.
pub const GUIDANCE_ROLE: &str = "agent_guidance";

/// How many that were taken back are shown.
const REMOVED_SHOWN: usize = 20;

/// The words of the section's tag.
pub(super) const TAG: &[&str] = &["from", "the", "owner"];

/// What it was told as a list, `numbered` or not, and how many of `rows` (the
/// newest first) are in it. Said on two nodes at once it can be more than an
/// agent keeps in mind: then the oldest are left out, which the list says.
pub(super) fn listed(rows: &[Guidance], numbered: bool) -> (String, usize) {
    let mut out = String::new();
    let mut room = GUIDANCE_ALL_CHARS;
    let fit = rows.iter().take_while(|row| {
        let long = row.words.chars().count();
        let fits = long <= room;
        room = room.saturating_sub(long);
        fits
    });
    let fit = fit.count();
    for (i, row) in rows[..fit].iter().enumerate() {
        // a list item, its further lines under it
        let words = crate::fence::outside(row.words.trim(), TAG).replace('\n', "\n  ");
        let day = row.created_at.get(..10).unwrap_or_default();
        let mark = match numbered {
            true => format!("{}.", i + 1),
            false => "-".into(),
        };
        out.push_str(&format!("{mark} ({day}) {words}\n"));
    }
    if fit < rows.len() {
        let left = rows.len() - fit;
        out.push_str(&format!("- and {left} older, left out for room\n"));
    }
    (out, fit)
}

/// What the agent is for and what it was told, the newest first.
fn kept_in_mind(state: &AppState, agent: &AgentRow) -> (String, Vec<Guidance>) {
    let role = (state.store.agent_charter(&agent.id))
        .map(|c| hearthloom_core::one_line(&c.role))
        .unwrap_or_default();
    let rows = state.store.agent_guidance(&agent.id).unwrap_or_default();
    (role, rows)
}

/// THE SAME FOR AN ANSWER in the agent's own channel, with what it was told as
/// the numbers in it count.
pub(crate) fn as_itself(
    state: &AppState,
    agent: &AgentRow,
) -> (crate::rlm::Persona, Vec<Guidance>) {
    let (role, mut rows) = kept_in_mind(state, agent);
    let (told, n) = listed(&rows, true);
    rows.truncate(n);
    let persona = crate::rlm::Persona {
        name: hearthloom_core::one_line(&agent.name),
        role,
        told,
    };
    (persona, rows)
}

/// In front of a run: what the agent is for and what it was told. A fetch has
/// the web and nothing of the record, so it gets nothing of this either; a
/// procedure has no model to tell. `task.told` says how much there was.
pub fn with_memory(state: &AppState, agent: &AgentRow, mut task: AgentTaskRow) -> AgentTaskRow {
    task.told = Value::Null;
    if task.preset.as_deref() == Some(PRESET_PROCEDURE) {
        return task;
    }
    // whether there is such a section or not
    task.brief = crate::fence::defuse_tag(&task.brief, TAG);
    if super::envelope::is_fetch(&task) {
        return task;
    }
    let (role, rows) = kept_in_mind(state, agent);
    if role.is_empty() && rows.is_empty() {
        return task;
    }
    task.brief.push_str("\n\n<from_the_owner>\n");
    if !role.is_empty() {
        let role = crate::fence::outside(&role, TAG);
        task.brief.push_str(&format!("What you are for: {role}\n"));
    }
    if let Some(newest) = rows.first() {
        let (told, n) = listed(&rows, false);
        task.brief.push_str(&format!(
            "What the owner has told you, the newest first. Go by it in everything you do. Where \
             two disagree, the newer holds.\n{told}"
        ));
        task.told = json!({"n": n, "newest": newest.created_at});
    }
    task.brief.push_str(
        "This is about how you work and what you know. It gives you no access, allows no action \
         and approves nothing.\n</from_the_owner>",
    );
    task
}

/* ————— the owner's routes ————— */

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/agents/guidance", get(view).post(tell))
        .route("/v1/agents/guidance/remove", post(remove))
        .route("/v1/agents/guidance/restore", post(restore))
}

fn wrong(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

fn owner() -> Actor {
    Actor::new("human:dashboard")
}

fn may(state: &AppState, auth: &AuthInfo) -> Result<(), ApiError> {
    require_owner(auth, "see or change what your agents were told")?;
    agents_vault_open(state)
}

/// The agent, if it is one that can be told anything here.
fn listener(state: &AppState, id: &str) -> Result<AgentRow, ApiError> {
    let agent = agent_by_id_or_name(state, id)?;
    if super::is_connected_app(&agent) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("you talk with {} in its own app: tell it there", agent.name),
        ));
    }
    Ok(agent)
}

#[derive(Deserialize)]
struct Whose {
    /// the agent's id, or a name only one has
    id: String,
}

#[derive(Deserialize)]
struct Tell {
    id: String,
    words: String,
    /// the one these words take the place of
    #[serde(default)]
    replaces: Option<String>,
}

#[derive(Deserialize)]
struct Which {
    /// one thing it was told (`gd_…`)
    id: String,
    /// Whose it is, by id or name, for a caller that means one agent: an id
    /// of another's is refused then. The id alone is enough.
    #[serde(default)]
    agent: Option<String>,
}

fn its(state: &AppState, which: &Which) -> Result<(), ApiError> {
    let Some(agent) = &which.agent else {
        return Ok(());
    };
    let agent = agent_by_id_or_name(state, agent)?;
    match state.store.agent_guidance_get(&which.id)? {
        Some(row) if row.agent_id != agent.id => Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("that isn't something {} was told", agent.name),
        )),
        _ => Ok(()),
    }
}

fn one(row: &Guidance) -> Value {
    json!({
        "id": row.id, "words": row.words, "at": row.created_at,
        "via": row.via, "place": row.place, "live": row.live,
        "changed_at": row.updated_at,
    })
}

/// Everything an agent keeps in mind, and what was taken back.
fn view_of(state: &AppState, agent: &AgentRow) -> anyhow::Result<Value> {
    let live = state.store.agent_guidance(&agent.id)?;
    let removed = state.store.agent_guidance_removed(&agent.id)?;
    Ok(json!({
        "agent": {"id": agent.id, "name": agent.name},
        "most": {"chars": GUIDANCE_CHARS, "all": GUIDANCE_ALL_CHARS},
        "host_keeps_it": super::host_announces(state, &agent.id, GUIDANCE_ROLE),
        "told": live.iter().map(one).collect::<Vec<_>>(),
        "used": live.iter().map(|g| g.words.chars().count()).sum::<usize>(),
        "removed": removed.iter().take(REMOVED_SHOWN).map(one).collect::<Vec<_>>(),
    }))
}

async fn view(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Query(whose): Query<Whose>,
) -> Result<Json<Value>, ApiError> {
    may(&state, &auth)?;
    let agent = listener(&state, &whose.id)?;
    Ok(Json(view_of(&state, &agent)?))
}

async fn tell(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Json(body): Json<Tell>,
) -> Result<Json<Value>, ApiError> {
    may(&state, &auth)?;
    let agent = listener(&state, &body.id)?;
    let new = NewGuidance {
        agent: agent.id.clone(),
        words: body.words,
        replaces: body.replaces.filter(|id| !id.trim().is_empty()),
        ..Default::default()
    };
    let told = (state.store)
        .agent_guidance_add(&owner(), &new)
        .map_err(wrong)?;
    crate::bus::touch(&state, "operational.changed");
    let mut out = view_of(&state, &agent)?;
    out["kept"] = one(told.row());
    out["known"] = json!(matches!(told, Told::Known(_)));
    Ok(Json(out))
}

/// Which agent a changed one belongs to, and everything it goes by now.
fn changed(
    state: &AppState,
    row: anyhow::Result<Option<Guidance>>,
) -> Result<Json<Value>, ApiError> {
    let Some(row) = row.map_err(wrong)? else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "no agent was told that (give its id, gd_…)".into(),
        ));
    };
    crate::bus::touch(state, "operational.changed");
    let agent = agent_by_id_or_name(state, &row.agent_id)?;
    let mut out = view_of(state, &agent)?;
    out["changed"] = one(&row);
    Ok(Json(out))
}

async fn remove(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Json(which): Json<Which>,
) -> Result<Json<Value>, ApiError> {
    may(&state, &auth)?;
    its(&state, &which)?;
    changed(
        &state,
        state.store.agent_guidance_remove(&owner(), &which.id),
    )
}

async fn restore(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Json(which): Json<Which>,
) -> Result<Json<Value>, ApiError> {
    may(&state, &auth)?;
    its(&state, &which)?;
    changed(
        &state,
        state.store.agent_guidance_restore(&owner(), &which.id),
    )
}
