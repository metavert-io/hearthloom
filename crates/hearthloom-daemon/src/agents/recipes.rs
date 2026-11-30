//! Agent recipes, run (0.5.102; the format is core `recipe.rs`, the note
//! kind core `AGENT_RECIPE_KIND`). The owner picks a recipe, fills in its
//! fields and gets a DRAFT — everything a task or standing order made from
//! it would be, worked out and shown before anything is made: the agent it
//! goes to and why, the objective as it will read (unseen characters
//! shown), what each kind of action it asks for would meet under that
//! agent's policy, its checks, and for an order its schedule. Nothing is
//! saved by a draft. RUN makes exactly what the draft showed, through the
//! paths that already exist: a task through `dispatch` (the policy, the
//! taint rule, the daily limit), an order through `checked_input` and
//! `order_create`. A recipe grants nothing: its `needs` are decided like
//! any task's, its `agent` is a preference the owner's pick overrides, and
//! a `never` refuses the draft. The objective is the owner's words (only
//! the owner writes a recipe), filled in with what the owner typed.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use hearthloom_core::recipe::{Check, Recipe, Suggested};
use hearthloom_core::store::{decide, Actor, AgentRow, ContentLabel, Decision, ACTION_CLASSES};

use crate::AppState;

/// What the owner sends to draft or run a recipe.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RunIn {
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// The owner's pick of agent (id or a name only one agent has).
    #[serde(default)]
    pub agent: Option<String>,
    /// Make a standing order rather than one task.
    #[serde(default)]
    pub order: bool,
    /// The order's name (default: the recipe's title).
    #[serde(default)]
    pub name: Option<String>,
    /// The time zone for the order's schedule (default UTC).
    #[serde(default)]
    pub tz: Option<String>,
    /// What the owner was shown — the draft's recipe digest, objective and
    /// agent: a run whose draft differs now (the recipe edited, another
    /// agent picked since) is refused, never made from what they didn't see.
    #[serde(default)]
    pub expect_digest: Option<String>,
    #[serde(default)]
    pub expect_objective: Option<String>,
    #[serde(default)]
    pub expect_agent: Option<String>,
}

/// One of the owner's recipes, read whole, or why it can't be.
struct Loaded {
    id: String,
    title: String,
    digest: String,
    recipe: Recipe,
    /// a recipe in the vault: what's made of it is too
    private: bool,
}

fn parse(body: &str) -> Result<Recipe> {
    Recipe::parse(body, ACTION_CLASSES)
}

fn load(state: &AppState, wanted: &str) -> Result<Loaded> {
    let wanted = wanted.trim();
    let all = state.store.agent_recipes(&state.home)?;
    let hits: Vec<_> = all
        .iter()
        .filter(|(n, _)| n.id == wanted || n.title.eq_ignore_ascii_case(wanted))
        .collect();
    let (note, body) = match hits.as_slice() {
        [one] => *one,
        [] => bail!("no recipe {wanted:?}"),
        _ => bail!("more than one recipe is called {wanted:?}: name it by its id"),
    };
    Ok(Loaded {
        id: note.id.clone(),
        title: note.title.clone(),
        digest: hearthloom_core::recipe::digest(body),
        recipe: parse(body)
            .map_err(|e| anyhow!("the recipe {:?} can't be read: {e:#}", note.title))?,
        private: note.scope == "private",
    })
}

/// The owner's recipes for the Agents page and the CLI: each read whole,
/// or with the reason it can't be.
pub fn list(state: &AppState) -> Result<Vec<Value>> {
    Ok(state
        .store
        .agent_recipes(&state.home)?
        .into_iter()
        .map(|(note, body)| match parse(&body) {
            Ok(r) => json!({
                "id": note.id, "title": note.title,
                "digest": hearthloom_core::recipe::digest(&body),
                "summary": r.summary, "needs": r.needs, "agent": r.agent,
                "fields": r.fields, "checks": r.checks, "report": r.report,
                "schedule": r.schedule, "skills": r.skills, "tools": r.tools,
            }),
            Err(e) => json!({"id": note.id, "title": note.title, "problem": format!("{e:#}")}),
        })
        .collect())
}

/// The agent a recipe goes to: the owner's pick, else the recipe's
/// preference, else the first agent whose harness suits every kind of
/// action it asks for (one that brings every action back for a decision
/// first), else the first one. Only agents switched on and not stopped.
fn choose(state: &AppState, recipe: &Recipe, wanted: Option<&str>) -> Result<(AgentRow, String)> {
    let usable: Vec<AgentRow> = super::all_agents(state)
        .into_iter()
        .map(|(a, _)| a)
        .filter(|a| a.enabled && !state.store.agent_stopped(&a.id))
        .collect();
    // an agent's id first; a name only when one agent has it — two agents
    // can share a name, and a name can read like another agent's id
    let named = |want: &str| -> Result<Option<AgentRow>> {
        let want = want.trim();
        if let Some(a) = usable.iter().find(|a| a.id == want) {
            return Ok(Some(a.clone()));
        }
        let hits: Vec<&AgentRow> = usable
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(want))
            .collect();
        match hits.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some((*one).clone())),
            _ => bail!("more than one agent is called {want:?}: pick it by its id"),
        }
    };
    if let Some(want) = wanted.filter(|w| !w.trim().is_empty()) {
        return named(want)?
            .map(|a| (a, "you picked it".to_string()))
            .ok_or_else(|| anyhow!("no agent {want:?} that's switched on and not stopped"));
    }
    if let Some(a) = match recipe.agent.as_deref() {
        Some(want) => named(want)?,
        None => None,
    } {
        return Ok((a, "the recipe asks for it".into()));
    }
    let suits = |a: &AgentRow| {
        super::harness_of(a).is_some_and(|h| {
            recipe
                .needs
                .iter()
                .all(|c| h.good_for.contains(&c.as_str()))
        })
    };
    let pick = usable
        .iter()
        .find(|a| suits(a) && super::harness_of(a).is_some_and(|h| h.sees_every_action()))
        .map(|a| {
            (
                a,
                "its harness suits the work and brings every action back to you",
            )
        })
        .or_else(|| {
            usable
                .iter()
                .find(|a| suits(a))
                .map(|a| (a, "its harness suits the work"))
        })
        .or_else(|| usable.first().map(|a| (a, "it's the only one switched on")));
    pick.map(|(a, why)| (a.clone(), why.to_string()))
        .ok_or_else(|| anyhow!("no agent is switched on — set one up on the Agents page"))
}

fn schedule_json(s: &Suggested, tz: &str) -> Value {
    match s {
        Suggested::Daily { at } => json!({"kind": "daily", "at": at, "tz": tz}),
        Suggested::Weekly { day, at } => json!({"kind": "weekly", "day": day, "at": at, "tz": tz}),
        Suggested::Hours { every } => json!({"kind": "hours", "every": every}),
    }
}

/// Everything a run of the recipe would make, made of nothing yet.
pub fn draft(state: &AppState, recipe_id: &str, input: &RunIn) -> Result<Value> {
    let loaded = load(state, recipe_id)?;
    let r = &loaded.recipe;
    if input.order && r.schedule.is_none() {
        bail!(
            "this recipe suggests no schedule, and a standing order needs one: run it as one task, \
             or make the order on the Agents page with a schedule or a trigger"
        );
    }
    if input.order && loaded.private {
        bail!(
            "this recipe is in your vault, and a standing order isn't: its runs would show its \
             text with the vault shut — run it as one task"
        );
    }
    let objective = r.fill(&input.fields)?;
    let (agent, why) = choose(state, r, input.agent.as_deref())?;
    let policy = state.store.effective_policy(Some(&agent.id))?;
    let needs = if r.needs.is_empty() {
        vec!["other".to_string()]
    } else {
        r.needs.clone()
    };
    // what dispatch will judge: for a harness that can't show every action,
    // everything it can do (`dispatch_classes`)
    let judged = super::dispatch_classes(&agent, &needs);
    let mut refused = None;
    let decisions: Vec<Value> = judged
        .iter()
        .map(|class| {
            let (said, reason) = match decide(&policy, class, None) {
                Decision::Auto => ("auto", String::new()),
                Decision::Ask(why) => ("ask", why),
                Decision::Never(why) => {
                    refused.get_or_insert_with(|| format!("{class}: {why}"));
                    ("never", why)
                }
            };
            json!({"class": class, "decision": said, "why": reason,
                   "asked_by_recipe": needs.contains(class)})
        })
        .collect();
    let mut notes = Vec::new();
    if !super::host_announces(state, &agent.id, super::CHECKS_ROLE) && !r.checks.is_empty() {
        notes.push(format!(
            "{}'s node runs an older Hearthloom: its file checks will wait for you",
            agent.name
        ));
    }
    if r.checks.iter().any(|c| matches!(c, Check::File { .. })) && !super::has_envelope(&agent) {
        notes.push(format!(
            "{} keeps no working folder Hearthloom can look in: its file checks can't be told",
            agent.name
        ));
    }
    if !r.skills.is_empty() || !r.tools.is_empty() {
        notes.push("the skills and tools this recipe names aren't handed to runs yet".to_string());
    }
    let tz = input.tz.clone().unwrap_or_else(|| "UTC".into());
    let order = input.order.then(|| {
        json!({
            "name": input.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| loaded.title.clone()),
            "schedule": r.schedule.as_ref().map(|s| schedule_json(s, &tz)),
            "report": r.report.clone().unwrap_or_default(),
        })
    });
    if loaded.private {
        notes.push(
            "the recipe is in your vault: the task shows only while your vault is open".into(),
        );
    }
    Ok(json!({
        "recipe": {"id": loaded.id, "title": loaded.title, "digest": loaded.digest},
        "private": loaded.private,
        "agent": {"id": agent.id, "name": agent.name, "harness": agent.harness, "why": why},
        "objective": objective,
        "objective_shown": hearthloom_core::unseen::reveal(&objective),
        "hidden": hearthloom_core::unseen::count(&objective),
        "needs": needs,
        "decisions": decisions,
        "refused": refused,
        "checks": r.checks,
        "order": order,
        "skills": r.skills,
        "tools": r.tools,
        "notes": notes,
    }))
}

/// Make what the draft shows: one task, or a standing order. Owner only
/// (the routes check); an order needs the vault open too, as every change
/// to orders does.
pub fn run(state: &AppState, recipe_id: &str, input: &RunIn) -> Result<Value> {
    let d = draft(state, recipe_id, input)?;
    if let Some(why) = d["refused"].as_str() {
        bail!("this agent's rules never allow {why}");
    }
    let differs = |expected: &Option<String>, now: &Value| {
        expected.as_deref().is_some_and(|e| Some(e) != now.as_str())
    };
    if differs(&input.expect_digest, &d["recipe"]["digest"])
        || differs(&input.expect_objective, &d["objective"])
        || differs(&input.expect_agent, &d["agent"]["id"])
    {
        bail!("what it would make changed since you drafted it — draft it again");
    }
    let actor = Actor::new("human:dashboard");
    let recipe = d["recipe"].clone();
    let checks: Vec<Check> = serde_json::from_value(d["checks"].clone())?;
    let objective = d["objective"].as_str().unwrap_or_default().to_string();
    let agent_id = d["agent"]["id"].as_str().unwrap_or_default().to_string();
    let needs: Vec<String> = serde_json::from_value(d["needs"].clone())?;
    if input.order {
        let order = &d["order"];
        let body = super::orders::OrderBody {
            agent: Some(agent_id),
            name: order["name"].as_str().map(String::from),
            objective: Some(objective),
            report: order["report"].as_str().map(String::from),
            schedule: Some(order["schedule"].clone()),
            trigger: None,
            procedure: None,
            needs: Some(needs),
            enabled: Some(true),
        };
        let checked = super::orders::checked_input(state, &body, None)?;
        let made = state.store.order_create(&actor, &checked)?;
        state
            .store
            .set_order_checks(&actor, &made.id, Some(&recipe), &checks)?;
        crate::bus::touch(state, "operational.changed");
        super::kick();
        let made = state.store.order(&made.id)?.unwrap_or(made);
        return Ok(json!({
            "order": super::orders::view(state, &made, chrono::Utc::now()),
            "draft": d,
        }));
    }
    let agent = state
        .store
        .agent(&agent_id)?
        .or_else(|| {
            super::all_agents(state)
                .into_iter()
                .map(|(a, _)| a)
                .find(|a| a.id == agent_id)
        })
        .ok_or_else(|| anyhow!("that agent is gone"))?;
    let task = state.store.create_agent_task_labelled(
        &actor,
        None,
        Some(&agent.id),
        &objective,
        &objective,
        &needs,
        None,
        d["private"].as_bool().unwrap_or(true),
        &[],
        None,
        &[ContentLabel::owner_words(&objective)],
    )?;
    state
        .store
        .set_task_checks(&actor, &task.id, Some(&recipe), &checks)?;
    super::dispatch(state, &actor, &agent, &task, false)?;
    crate::bus::touch(state, "operational.changed");
    let task = state.store.agent_task(&task.id)?.unwrap_or(task);
    Ok(json!({
        "task": super::task_card(state, &task)?,
        "checks": super::checks::card(state, &task.id),
        "draft": d,
    }))
}

/// Write a new recipe (the owner's, as a note of its kind): refused unless
/// it reads whole.
pub fn create(state: &AppState, title: &str, body: &str, private: bool) -> Result<Value> {
    let title = title.trim();
    if title.is_empty() {
        bail!("a recipe needs a title");
    }
    parse(body)?;
    let id = state.store.create_note_kind(
        &Actor::new("human:dashboard"),
        &state.home,
        title,
        body,
        &[],
        if private { "private" } else { "personal" },
        None,
        hearthloom_core::store::NATIVE_ORIGIN,
        None,
        hearthloom_core::store::AGENT_RECIPE_KIND,
    )?;
    crate::bus::touch(state, "operational.changed");
    Ok(json!({"id": id, "title": title}))
}
