//! WORK SUGGESTED FOR AN AGENT (v92): an agent, an app or a program writes down
//! work one of the owner's agents could do. It waits for the owner in "Needs
//! your decision", after the approvals (a run waits on each of those), and is
//! nobody's task before they answer. It is kept with the tasks agents make
//! (own_tasks.rs; core `suggests`), under the same caps, and every door that
//! takes one comes through `suggest`:
//! `propose_memory` and `/v1/propose` (kind `assignment`), the MCP `tasks` tool
//! (`for_agent`) and `/v1/tasks/proposals`.
//!
//! - THE ANSWER NEVER TELLS WHETHER THERE IS SUCH AN AGENT, nor what it may do:
//!   the name is kept as it was written, and looked up only for the owner.
//! - NOTHING STARTS BY ITSELF, whatever the agent's rules: `start` is the
//!   owner's alone.
//! - THE OWNER'S WORDS ARE THE ONES THE OWNER SAW. The card shows the line, so a
//!   line alone starts at once. What more there is must have been opened
//!   (`seen`, the digest of exactly what was shown) or written anew by them.
//! - A REFUSAL CHANGES NOTHING. Whatever could refuse is asked first
//!   (`handoff::check`); then the suggestion ends and the owner's task is made,
//!   together, and it is given as any other (`handoff::give`), by the agent's
//!   own rules.
//! - WHAT CAME OF THE VAULT shows, counts and is answered only with it open, and
//!   its bell says nothing. Its note stays there: the agent gets the line, or all
//!   the owner writes in its place.

use std::fmt;

use anyhow::{anyhow, bail, Result};
use hearthloom_core::one_line;
use hearthloom_core::store::{
    split_work, suggested_name, Actor, AgentRow, AgentTodoRow, ContentLabel, NewAgentTodo, Split,
    TaskNote, AGENT_ORIGIN, NATIVE_ORIGIN, TODO_OWNER,
};
use serde_json::{json, Value};

use super::clearance::{KeyAccess, KeyReads};
use super::given_note::GiveNote;
use super::handoff::{self, Choosing, Give};
use super::own_tasks::{self, area_of, owners_look, Said};
use super::supervision;
use crate::http::AuthInfo;
use crate::AppState;

/// The maker of what came with the owner's own sign-in: a program using it.
/// All of them together, since only the name they give tells them apart.
const A_PROGRAM: &str = "program";

const LINK: &str = "#/agents/decisions";

/// Who suggests it, as the server knows them.
pub enum By {
    Agent(Box<AgentRow>),
    /// A key that is no agent's, or the owner's own sign-in.
    Program {
        id: String,
        name: String,
        actor: String,
    },
}

impl By {
    /// `from`: the name to show, which only the owner's own sign-in chooses.
    /// Without one it is "a program": never the owner, who didn't see it.
    pub fn of(
        state: &AppState,
        auth: &AuthInfo,
        access: Option<&KeyAccess>,
        from: Option<&str>,
    ) -> Result<By> {
        if let Some(claims) = &auth.0 {
            if access.is_some_and(|a| matches!(a.reads, KeyReads::Refused(_))) {
                bail!("this key can't do that now");
            }
            let agent = access
                .and_then(|a| a.agent.as_deref())
                .or(claims.grants.as_ref().and_then(|g| g.agent.as_deref()));
            if let Some(id) = agent {
                let agent = state.store.agent(id)?;
                return Ok(By::Agent(Box::new(agent.ok_or_else(|| {
                    anyhow!("this key's agent doesn't live on this node")
                })?)));
            }
            if !crate::http::is_owner_claims(claims, claims.grants.is_some()) {
                return Ok(By::Program {
                    id: format!("key:{}", claims.id),
                    name: one_line(&claims.name),
                    actor: claims.agent_actor(),
                });
            }
        }
        let name = suggested_name(from.unwrap_or(""));
        let name = Some(name).filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| "a program".into());
        Ok(By::Program {
            id: A_PROGRAM.into(),
            actor: format!("agent:{name}"),
            name,
        })
    }

    /// The name in an actor that the owner's sign-in gave: `agent:planner`, or
    /// `agent:key:planner`, as a key's is written.
    pub fn name_in(actor: &str) -> &str {
        match actor.trim().strip_prefix("agent:") {
            Some("mcp") | None => "a program",
            Some(name) => name.strip_prefix("key:").unwrap_or(name),
        }
    }

    fn wrote(&self, state: &AppState, said: Said) -> Result<NewAgentTodo> {
        match self {
            By::Agent(agent) => Ok(own_tasks::written(state, agent, said)?.0),
            By::Program { id, name, .. } => {
                let locked = state.store.vault_status().0;
                Ok(NewAgentTodo {
                    creator: id.clone(),
                    creator_name: name.clone(),
                    labels: vec![ContentLabel::outside(&format!("what {name} wrote"), locked)],
                    // with the vault open it may say what is in there
                    sensitive: !locked,
                    node: super::node_id(state),
                    ..said.into_todo()
                })
            }
        }
    }
}

/// One piece of work for an agent, `agent` being its name as written, or "".
#[derive(Debug, Default, Clone, Copy)]
pub struct Suggestion<'a> {
    pub said: Said<'a>,
    pub agent: &'a str,
}

/// KEEP THESE FOR THE OWNER, all or none.
pub fn suggest(state: &AppState, by: &By, work: &[Suggestion]) -> Result<Vec<AgentTodoRow>> {
    if work.is_empty() {
        bail!("say what should be done");
    }
    let mut new = Vec::with_capacity(work.len());
    for one in work {
        new.push(NewAgentTodo {
            assignee: TODO_OWNER.into(),
            assignee_name: "the owner".into(),
            suggests: Some(suggested_name(one.agent)),
            ..by.wrote(state, one.said)?
        });
    }
    let actor = match by {
        By::Agent(agent) => own_tasks::by_agent(agent),
        By::Program { actor, .. } => Actor::new(actor.clone()),
    };
    let made = state.store.agent_todos_add(&actor, &new)?;
    for t in &made {
        ring(state, t);
    }
    crate::bus::touch(state, "operational.changed");
    Ok(made)
}

/// What whoever suggested it is told.
pub fn answer(made: &AgentTodoRow) -> Value {
    json!({"id": made.id, "line": made.words, "has_note": !made.note.is_empty()})
}

/// An entry of a proposal (`propose_memory`, `/v1/propose`) that asks for work.
pub fn in_entry(entry: &Value) -> Suggestion<'_> {
    let text = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| entry[*k].as_str().filter(|t| !t.trim().is_empty()))
            .unwrap_or("")
    };
    Suggestion {
        said: Said {
            text: text(&["request", "text", "description"]),
            note: text(&["note"]),
            done_when: text(&["done_when"]),
        },
        agent: text(&["agent"]),
    }
}

/// The owner's bell, once. It says who and for whom, never what; nothing at
/// all of one that shows only with the vault open.
fn ring(state: &AppState, t: &AgentTodoRow) {
    let title = if area_of(state, t) == "private" {
        "Somebody suggests work for an agent (unlock the vault to see it)".to_string()
    } else {
        let agent = match t.suggests.as_deref() {
            Some("") | None => "one of your agents",
            Some(name) => name,
        };
        format!("{} suggests work for {agent}", t.creator_name)
    };
    let _ = state.store.notify(
        &Actor::new("system:handoff"),
        "system:handoff",
        "info",
        &title,
        "Nothing starts until you say so.",
        Some((LINK, Some("see it"))),
        Some(&format!("job-proposed:{}", t.id)),
    );
    crate::bus::touch(state, "notification.created");
}

/* ————— the owner's side ————— */

/// Is there more to it than its line, which is all that a card shows?
fn says_more(t: &AgentTodoRow) -> bool {
    !t.note.is_empty() || !t.done_when.is_empty()
}

/// The sha-256 of what it says: exactly what the owner was shown.
fn digest(t: &AgentTodoRow) -> String {
    use sha2::{Digest, Sha256};
    let all = json!([t.words, t.note, t.done_when]).to_string();
    format!("{:x}", Sha256::digest(all.as_bytes()))
}

fn card(state: &AppState, agents: &[(AgentRow, String)], t: &AgentTodoRow) -> Value {
    let wanted = t.suggests.as_deref().unwrap_or("");
    let agent = supervision::find_in(agents, wanted).ok();
    let in_vault = area_of(state, t) == "private";
    let cannot = agent.as_ref().and_then(|a| {
        handoff::cannot_take(state, a).or((in_vault && super::is_connected_app(a))
            .then(|| "It is in your vault, which no connected app sees.".into()))
    });
    json!({
        "kind": "job", "id": t.id,
        "agent": agent.as_ref().map_or(wanted, |a| a.name.as_str()),
        "agent_id": agent.as_ref().map(|a| &a.id), "cannot": cannot,
        "from": t.creator_name, "what": t.words, "has_note": says_more(t),
        "in_vault": in_vault, "at": t.created_at, "link": LINK,
        "note_left": (in_vault && !t.note.is_empty()).then_some(
            "Its full instructions are in your vault and stay there: the agent won't get them."
        ),
    })
}

/// Every one that waits and that this viewer may see, newest first: what is
/// left out is counted nowhere.
pub fn waiting(state: &AppState) -> Result<Vec<Value>> {
    let all = state.store.agent_todos_suggested()?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let agents = super::all_agents(state);
    let shown = own_tasks::shown(state, &all);
    Ok(all
        .iter()
        .zip(shown)
        .filter(|(_, shown)| *shown)
        .map(|(t, _)| card(state, &agents, t))
        .collect())
}

/// Why the owner's answer wasn't taken.
#[derive(Debug)]
pub enum Refused {
    /// None such, or not for this viewer, or it has ended.
    Gone,
    /// What it says wasn't read as it is.
    NotSeen,
    /// Somebody answered at the same moment.
    Answered,
    /// It can't be given like this.
    Cannot(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refused::Gone => "This isn't waiting any more.",
            Refused::NotSeen => "Open the full instructions first.",
            Refused::Answered => "This was just answered.",
            Refused::Cannot(why) => why,
        })
    }
}

impl std::error::Error for Refused {}

impl From<anyhow::Error> for Refused {
    fn from(why: anyhow::Error) -> Self {
        Refused::Cannot(format!("{why:#}"))
    }
}

fn open_one(state: &AppState, id: &str) -> std::result::Result<AgentTodoRow, Refused> {
    owners_look(state, id)
        .ok()
        .filter(|t| t.assignee == TODO_OWNER && t.suggests.is_some())
        .ok_or(Refused::Gone)
}

/// One with all it says, and the digest that tells it was read.
pub fn whole(state: &AppState, id: &str) -> std::result::Result<Value, Refused> {
    let t = open_one(state, id)?;
    let mut out = card(state, &super::all_agents(state), &t);
    out["note"] = json!(Some(&t.note).filter(|n| !n.is_empty()));
    out["done_when"] = json!(Some(&t.done_when).filter(|w| !w.is_empty()));
    out["digest"] = json!(digest(&t));
    Ok(out)
}

/// How the owner starts one. What is None stays as it was suggested.
#[derive(Debug, Default, Clone, Copy)]
pub struct Start<'a> {
    pub seen: Option<&'a str>,
    /// An agent, a connected app, or `ask`.
    pub to: Option<&'a str>,
    pub request: Option<&'a str>,
    /// Blank: none goes along.
    pub note: Option<&'a str>,
    pub done_when: Option<&'a str>,
    pub decides: &'a str,
}

/// What came of it: the owner's new task, and who has it.
pub struct Started {
    pub task: String,
    /// As `handoff::give` answers.
    pub given: Value,
    /// Ask is to choose the agent: the route runs it, then `ask_ended`.
    pub ask: Option<Choosing>,
}

/// THE OWNER STARTS ONE. See the head of this file for the order of it.
pub fn start(state: &AppState, id: &str, how: &Start) -> std::result::Result<Started, Refused> {
    let t = open_one(state, id)?;
    let unread = (how.note.is_none() && !t.note.is_empty())
        || (how.done_when.is_none() && !t.done_when.is_empty());
    match how.seen {
        Some(seen) if seen != digest(&t) => return Err(Refused::NotSeen),
        None if unread => return Err(Refused::NotSeen),
        _ => {}
    }
    let Split { line, rest } = split_work(
        how.request.unwrap_or(&t.words),
        Some(how.note.unwrap_or(&t.note)),
        "",
    );
    // the one named, which whoever suggested it can't make `ask`
    let to = match how.to.map(str::trim).filter(|to| !to.is_empty()) {
        Some(to) => to.to_string(),
        None => {
            supervision::find(state, t.suggests.as_deref().unwrap_or(""))
                .map_err(|_| Refused::Cannot("Choose an agent.".into()))?
                .id
        }
    };
    let area = area_of(state, &t);
    // what is more than a line goes with the note, and one in the vault goes
    // nowhere: then the owner's words go whole
    let whole = how.request.filter(|_| area == "private");
    let give = Give {
        to: &to,
        request: whole.unwrap_or(&line),
        when: how.done_when.unwrap_or(&t.done_when),
        decides: how.decides,
        via: None,
        note: GiveNote::Unseen,
    };
    handoff::check(state, &give, area, rest.as_deref())?;

    // a note is the owner's only when none of it was suggested
    let origin = if t.note.is_empty() {
        NATIVE_ORIGIN
    } else {
        AGENT_ORIGIN
    };
    let owner = Actor::new("human:dashboard");
    let task = state
        .store
        .agent_todo_take(
            &owner,
            &state.home,
            id,
            &line,
            rest.as_deref(),
            "",
            area,
            origin,
        )?
        .ok_or(Refused::Answered)?;
    crate::bus::touch(state, "operational.changed");
    let when = give.when;
    hand_over(state, &task, give, rest.as_deref())
        .map_err(|why| Refused::Cannot(yours_now(&format!("{why:#}"), when)))
}

/// Why nobody has the task just made. What "done" means goes with the
/// hand-over, never into the task, so one that failed says it here.
pub(super) fn yours_now(why: &str, when: &str) -> String {
    let why = why.trim_end();
    let stop = if why.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    let when = match when.trim() {
        "" => String::new(),
        when => format!(" What was to count as done isn't in it: “{when}”"),
    };
    format!("{why}{stop} It is a task on your list now.{when}")
}

/// Give the task just made, its note as the owner read it. One that isn't what
/// was written a moment ago was read by nobody.
fn hand_over(state: &AppState, id: &str, give: Give, wrote: Option<&str>) -> Result<Started> {
    let task = state
        .store
        .task(id)?
        .ok_or_else(|| anyhow!("the task couldn't be read back."))?;
    let now = state.store.task_text(&state.home, &task)?.note;
    let note = match &now {
        TaskNote::Here(note) if wrote.is_some_and(|w| w.trim() == note.text.trim()) => {
            GiveNote::Seen {
                id: note.id.as_deref(),
                version: note.version,
                text: wrote,
            }
        }
        _ => GiveNote::Unseen,
    };
    let give = Give { note, ..give };
    let (mut given, ask) = if give.to == handoff::ASK {
        let asked = handoff::ask_begins(state, id, &give)?;
        (asked.answer.clone(), Some(asked))
    } else {
        (handoff::give(state, id, &give)?, None)
    };
    given["task_id"] = json!(id);
    Ok(Started {
        task: id.to_string(),
        given,
        ask,
    })
}
