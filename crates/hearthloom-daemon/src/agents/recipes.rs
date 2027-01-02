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
    /// The ask whose suggestion this is (Ask's `recipe` fence): when that
    /// ask had read words the owner didn't write, the fields it filled in
    /// may carry them, and the task is tainted.
    #[serde(default)]
    pub from_ask: Option<String>,
}

/// One recipe, read whole: the owner's own (a note), or one an installed
/// ember brings (0.5.102) — its publisher's words, usable only once the
/// owner adopted it at its text.
struct Loaded {
    id: String,
    title: String,
    digest: String,
    recipe: Recipe,
    /// a recipe in the vault: what's made of it is too
    private: bool,
    from_ember: Option<FromEmber>,
}

struct FromEmber {
    ember: String,
    /// Signed with one of the owner's own publisher keys: their words.
    owners_own: bool,
    contribution: hearthloom_core::store::Contribution,
}

/// Why a task from an ember's recipe is tainted (the draft judges with the
/// same words the run records).
fn publisher_taint(ember: &str) -> String {
    format!("a recipe from the ember {ember} — its publisher's words")
}

/// An ember recipe's id: `ember:<ember>:<package path>`.
fn ember_id(c: &hearthloom_core::store::Contribution) -> String {
    format!("ember:{}:{}", c.ember, c.item)
}

fn parse(body: &str) -> Result<Recipe> {
    Recipe::parse(body, ACTION_CLASSES)
}

fn load(state: &AppState, wanted: &str) -> Result<Loaded> {
    let wanted = wanted.trim();
    let embers: Vec<_> = state
        .store
        .usable_ember_contributions()?
        .into_iter()
        .filter(|c| c.kind == "recipe")
        .collect();
    let all = state.store.agent_recipes(&state.home)?;
    let ember_hit =
        match embers.iter().find(|c| ember_id(c) == wanted) {
            Some(c) => Some(c),
            // by title only when no note of the owner's has it, and only one
            // ember recipe does (titles come from file names: two embers can
            // both ship `deps-check.md`)
            None if all
                .iter()
                .any(|(n, _)| n.title.eq_ignore_ascii_case(wanted)) =>
            {
                None
            }
            None => {
                let named: Vec<_> = embers
                    .iter()
                    .filter(|c| c.title.eq_ignore_ascii_case(wanted))
                    .collect();
                match named.as_slice() {
                    [] => None,
                    [one] => Some(*one),
                    _ => bail!(
                    "more than one ember brings a recipe called {wanted:?}: name it by its id ({})",
                    named.iter().map(|c| ember_id(c)).collect::<Vec<_>>().join(", ")
                ),
                }
            }
        };
    if let Some(c) = ember_hit {
        return Ok(Loaded {
            id: ember_id(c),
            title: c.title.clone(),
            digest: c.digest.clone(),
            recipe: parse(&c.body)
                .map_err(|e| anyhow!("the recipe {:?} can't be read: {e:#}", c.title))?,
            private: false,
            from_ember: Some(FromEmber {
                ember: c.ember.clone(),
                owners_own: crate::plugins::owners_own(state, c),
                contribution: c.clone(),
            }),
        });
    }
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
        from_ember: None,
    })
}

/// The owner's recipes for the Agents page and the CLI: each read whole,
/// or with the reason it can't be.
pub fn list(state: &AppState) -> Result<Vec<Value>> {
    let from_embers: Vec<Value> = state
        .store
        .usable_ember_contributions()?
        .into_iter()
        .filter(|c| c.kind == "recipe")
        .map(|c| {
            let owners_own = crate::plugins::owners_own(state, &c);
            let mut v = match parse(&c.body) {
                Ok(r) => json!({
                    "summary": r.summary, "needs": r.needs, "agent": r.agent,
                    "fields": r.fields, "checks": r.checks, "report": r.report,
                    "schedule": r.schedule, "skills": r.skills, "tools": r.tools,
                }),
                Err(e) => json!({"problem": format!("{e:#}")}),
            };
            v["id"] = json!(ember_id(&c));
            v["title"] = json!(c.title);
            v["digest"] = json!(c.digest);
            v["ember"] = json!(c.ember);
            v["adopted"] = json!(c.adopted());
            v["adopted_agents"] = json!(c.adopted_agents);
            v["owners_own"] = json!(owners_own);
            v["text"] = json!(hearthloom_core::unseen::reveal(&c.body));
            v
        })
        .collect();
    let mut out: Vec<Value> = state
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
        .collect();
    out.extend(from_embers);
    Ok(out)
}

/// The agent a recipe goes to: the owner's pick, else the recipe's
/// preference, else the first agent whose harness suits every kind of
/// action it asks for (one that brings every action back for a decision
/// first), else the first one. Only agents switched on and not stopped,
/// and never a connected app (Hearthloom never runs one).
fn choose(state: &AppState, recipe: &Recipe, wanted: Option<&str>) -> Result<(AgentRow, String)> {
    let usable: Vec<AgentRow> = super::all_agents(state)
        .into_iter()
        .map(|(a, _)| a)
        .filter(|a| a.enabled && !super::is_connected_app(a) && !state.store.agent_stopped(&a.id))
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
        .find(|a| suits(a) && super::harness_of(a).is_some() && super::unseen_harness(a).is_none())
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
    if let Some(e) = &loaded.from_ember {
        if !e.contribution.adopted() {
            bail!(
                "this recipe comes from the ember {} and isn't adopted yet: read it and adopt it \
                 first (☰ → Agents → recipes, or `hearthloom ember adopt {} {}`)",
                e.ember,
                e.ember,
                e.contribution.item
            );
        }
        if input.order && !e.owners_own {
            bail!(
                "a recipe from the ember {} makes one task at a time: a standing order would carry \
                 its publisher's words as yours on every run",
                e.ember
            );
        }
    }
    // a script check runs a script its recipe's writer chose, on this
    // machine: only the owner chooses one (their own recipe, or an ember
    // signed with their own key)
    if loaded.from_ember.as_ref().is_some_and(|e| !e.owners_own)
        && r.checks.iter().any(|c| matches!(c, Check::Script { .. }))
    {
        bail!(
            "this ember's recipe carries a script check, which would run a script its publisher \
             chose: only your own recipes (or an ember signed with your own key) may"
        );
    }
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
    if let Some(e) = &loaded.from_ember {
        if !e.contribution.adopted_for(&agent.id) {
            bail!(
                "you adopted this recipe for other agents, not {}",
                agent.name
            );
        }
    }
    let policy = state.store.effective_policy(Some(&agent.id))?;
    let needs = if r.needs.is_empty() {
        vec!["other".to_string()]
    } else {
        r.needs.clone()
    };
    // what dispatch will judge: for a harness that can't show every action,
    // everything it can do (`dispatch_classes`)
    let judged = super::dispatch_classes(&agent, &needs);
    // judged as the run will be: an ember's text not the owner's taints it
    let taint = loaded
        .from_ember
        .as_ref()
        .filter(|e| !e.owners_own)
        .map(|e| publisher_taint(&e.ember));
    let mut refused = None;
    let decisions: Vec<Value> = judged
        .iter()
        .map(|class| {
            let (said, reason) = match decide(&policy, class, taint.as_deref()) {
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
    if let Some(e) = &loaded.from_ember {
        notes.push(if e.owners_own {
            format!(
                "from the ember {}, signed with your own publisher key: your own words",
                e.ember
            )
        } else {
            format!(
                "from the ember {}: its publisher's words, so the task is treated like anything \
                 you didn't write — every action it takes asks you first",
                e.ember
            )
        });
    }
    if !super::host_announces(state, &agent.id, super::CHECKS_ROLE) && !r.checks.is_empty() {
        notes.push(format!(
            "{}'s node runs an older Hearthloom, which answers no check: its file checks can't \
             be told there (answered so), and its questions wait for you",
            agent.name
        ));
    }
    if r.checks
        .iter()
        .any(|c| matches!(c, Check::File { .. } | Check::Script { .. }))
        && !super::harness_of(&agent).is_some_and(|h| h.local_folder)
    {
        notes.push(format!(
            "{} keeps no working folder Hearthloom can look in: its file and script checks can't be told",
            agent.name
        ));
    }
    // what it asks the agent to be given: each skill and tool server must be
    // granted to it (☰ → Agents → tools), or the draft says what's missing
    // and nothing is made (tools.rs). An agent that lives on another node
    // keeps its grants there: said, and checked when it runs there.
    let mut missing = Vec::new();
    let asks_for = !r.tools.is_empty() || !r.skills.is_empty();
    let here = state.store.agent(&agent.id).ok().flatten().is_some();
    if asks_for && !super::has_envelope(&agent) {
        missing.push(format!(
            "skills and tool servers, which only Claude Code agents (and tool servers, Codex \
             and Antigravity agents) are given ({} isn't one)",
            agent.name
        ));
    } else if !r.skills.is_empty() && !super::takes_skills(&agent) {
        missing.push(format!(
            "skills, which only Claude Code agents are given ({} isn't one)",
            agent.name
        ));
    } else if asks_for && !here {
        notes.push(format!(
            "{} lives on another of your machines: the skills and tool servers this recipe needs \
             are checked there when it runs",
            agent.name
        ));
    } else if asks_for {
        let given = super::tools::bridge_of(&agent);
        for tool in &r.tools {
            if super::tools::server(state, tool).is_none() {
                missing.push(format!(
                    "the tool server {tool} (not registered on this node)"
                ));
            } else if !given.tools.iter().any(|g| &g.server == tool) {
                missing.push(format!(
                    "the tool server {tool} (not granted to {})",
                    agent.name
                ));
            }
        }
        let usable = state.store.usable_ember_contributions().unwrap_or_default();
        for skill in &r.skills {
            // named by its id (`<ember>:<item>`), or a name only one skill has
            let named: Vec<_> = usable
                .iter()
                .filter(|c| {
                    c.kind == "skill"
                        && (format!("{}:{}", c.ember, c.item) == *skill
                            || c.title.eq_ignore_ascii_case(skill))
                })
                .collect();
            match named.as_slice() {
                [] => missing.push(format!("the skill {skill} (no ember here brings it)")),
                [c] => {
                    let id = format!("{}:{}", c.ember, c.item);
                    if !given.skills.contains(&id) {
                        missing.push(format!(
                            "the skill {skill} (not handed to {}'s runs)",
                            agent.name
                        ));
                    } else if let Err(why) = super::tools::handable(state, &agent, c) {
                        missing.push(format!("the skill {skill} ({why})"));
                    }
                }
                _ => missing.push(format!(
                    "the skill {skill} (more than one ember brings a skill of that name: name it by its id)"
                )),
            }
        }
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
    let source = loaded
        .from_ember
        .as_ref()
        .map(|e| json!({"ember": e.ember, "owners_own": e.owners_own}));
    Ok(json!({
        "recipe": {"id": loaded.id, "title": loaded.title, "digest": loaded.digest},
        "private": loaded.private,
        "source": source,
        "agent": {"id": agent.id, "name": agent.name, "harness": agent.harness, "why": why},
        "objective": objective,
        "objective_shown": hearthloom_core::unseen::reveal(&objective),
        "hidden": hearthloom_core::unseen::count(&objective),
        "needs": needs,
        "decisions": decisions,
        "refused": refused,
        // what it needs the agent to be given and isn't: nothing is made
        "missing": missing,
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
    if let Some(missing) = d["missing"].as_array().filter(|m| !m.is_empty()) {
        bail!(
            "{} isn't given what this recipe needs: {}",
            d["agent"]["name"].as_str().unwrap_or("the agent"),
            missing
                .iter()
                .filter_map(|m| m.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        );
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
    // whose words the brief is: the owner's (their recipe, or one signed
    // with their own key), or an ember publisher's — fixed text that every
    // clearance may carry (`package_words`), but that taints the task, so
    // every action it takes asks first (the taint rule)
    let from_publisher = d["source"]["ember"]
        .as_str()
        .filter(|_| d["source"]["owners_own"] != json!(true))
        .map(String::from);
    // a suggestion from an ask that read outside text: its fields can carry it
    let ask_taint = match input.from_ask.as_deref().filter(|a| !a.trim().is_empty()) {
        Some(ask) => match state.store.ask_turns_tainted(&[ask.to_string()]) {
            Ok(t) => t.map(|why| format!("filled in by Ask after it read {why}")),
            Err(_) => Some("filled in by an ask whose reads couldn't be told".to_string()),
        },
        None => None,
    };
    let (tainted, taint_labels, brief_labels) = match &from_publisher {
        None => (None, vec![], vec![ContentLabel::owner_words(&objective)]),
        Some(ember) => {
            let mut labels = vec![ContentLabel::package_words(
                ember,
                d["recipe"]["digest"].as_str().unwrap_or(""),
            )];
            let values: Vec<String> = input
                .fields
                .values()
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .collect();
            if !values.is_empty() {
                labels.push(ContentLabel::owner_words(&values.join("\n")));
            }
            (
                Some(publisher_taint(ember)),
                vec![ContentLabel::outside(
                    &format!("a recipe from the ember {ember}"),
                    true,
                )],
                labels,
            )
        }
    };
    let (tainted, mut taint_labels) = (tainted, taint_labels);
    let tainted = tainted.or_else(|| ask_taint.clone());
    if let Some(why) = &ask_taint {
        taint_labels.push(ContentLabel::outside(why, true));
    }
    let task = state.store.create_agent_task_labelled(
        &actor,
        None,
        Some(&agent.id),
        &objective,
        &objective,
        &needs,
        tainted.as_deref(),
        d["private"].as_bool().unwrap_or(true),
        &taint_labels,
        None,
        &brief_labels,
    )?;
    state
        .store
        .set_task_checks(&actor, &task.id, Some(&recipe), &checks)?;
    // a host that runs no checks never answers a file check, and the owner
    // can't: said now, so the task's checks don't wait for good
    if !super::host_announces(state, &agent.id, super::CHECKS_ROLE) {
        for (index, check) in checks.iter().enumerate() {
            if matches!(check, Check::File { .. } | Check::Script { .. }) {
                state.store.answer_task_check(
                    &Actor::new("system:checks"),
                    &task.id,
                    index,
                    None,
                    "its node runs an older Hearthloom, which can't look",
                )?;
            }
        }
    }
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
