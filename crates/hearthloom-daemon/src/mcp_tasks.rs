//! The MCP `tasks` tool (v85): THE TO-DO LIST for other programs — one tool,
//! its modes as parameters. The owner's Desk is where work is asked for and
//! where it stands (agents/handoff.rs); this is the same list, from outside.
//! What a caller may do depends on who it is (`caller`), and the definition
//! it is shown names only its own modes:
//!
//! - THE OWNER (no key on an open node, a session, an owner key): every mode
//!   but an agent's. `give` hands a to-do to one of the agents Hearthloom
//!   runs and ALWAYS waits for the owner's OK in Hearthloom, whatever the
//!   agent's rules: a program wrote those words, and nobody saw them.
//! - A KEY WITH A TASKS GRANT (or an ordinary key's `read`/`write` scope):
//!   `list`, `get`, and with write `add` and `done`, as on `/v1/tasks`. Of a
//!   to-do an agent has it learns that much and how it stands, never which
//!   agent: that isn't in its grant.
//! - WORK FOR AN AGENT (`add` with `for_agent`), from any of them, is only
//!   suggested: it is on nobody's list, and waits for the owner in Hearthloom
//!   (agents/suggested.rs). The answer never tells whether there is such an
//!   agent.
//! - AN AGENT'S KEY (a connected app, or an agent with a key): the to-dos
//!   the owner gave it, and of those only the words handed over, and the
//!   tasks agents made that are its own (agents/own_tasks.rs): `add` makes
//!   one for itself, for another agent, or as a proposal to the owner. On
//!   what the owner gave it, `start`, `done` and `not_done` are for a
//!   connected app; an agent Hearthloom runs has finished when its run ends.
//!   `tell` keeps a message for the owner (agents/agent_log.rs).
//!   This needs no grant and shows nothing of the owner's list.

use anyhow::{anyhow, bail, Result};
use hearthloom_core::store::{is_agent_todo, NewTask, NoteWriter, TaskNote, TaskRow};
use serde_json::{json, Value};

use crate::agents::clearance::{KeyAccess, KeyReads};
use crate::agents::given_note::GiveNote;
use crate::agents::own_tasks::Said;
use crate::agents::{agent_log, handoff, own_tasks, suggested};
use crate::http::AuthInfo;
use crate::task_words::TaskReach;
use crate::AppState;

pub const NAME: &str = "tasks";

/// The most to-dos one `list` shows of each group.
const LISTED: usize = 50;

const FOR_AGENT: &str = "add: suggest this as work for one of the owner's agents, by its name (blank: they choose). It waits for the owner, and nothing runs before they start it";

/// What `initialize` tells a caller that has this tool.
pub const GUIDANCE: &str = "tasks is the owner's to-do list and the work handed to their agents: list shows whose turn each one is.";
/// ...and an agent's key.
pub const AGENT_GUIDANCE: &str = "tasks shows what the owner gave you to do and what you left yourself: call it with mode list when you start, then report done or not_done. Use mode add for work that is left, not for every step.";

/// What an answer says when a to-do's words were more than a line.
pub const MOVED: &str =
    "a to-do is one short line: the rest of what you wrote is in its note, word for word";

/// Who is calling, as far as this tool goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    Owner,
    Key { write: bool },
    Agent(String),
    Nobody,
}

impl Caller {
    fn modes(&self) -> &'static [&'static str] {
        match self {
            Caller::Owner => &["list", "get", "add", "done", "give", "take_back"],
            Caller::Key { write: true } => &["list", "get", "add", "done"],
            Caller::Key { write: false } => &["list", "get"],
            Caller::Agent(_) => &["list", "get", "add", "start", "done", "not_done", "tell"],
            Caller::Nobody => &[],
        }
    }
}

pub fn caller(auth: &AuthInfo, access: Option<&KeyAccess>) -> Caller {
    let Some(claims) = &auth.0 else {
        return Caller::Owner;
    };
    if let Some(grants) = &claims.grants {
        // whose key it is, as the reads resolved it: an older agent's key
        // names its agent only on the agent's row (`agent_of_key`)
        let agent = access.and_then(|a| a.agent.as_ref());
        if let Some(agent) = agent.or(grants.agent.as_ref()) {
            return match access.map(|a| &a.reads) {
                None | Some(KeyReads::Refused(_)) => Caller::Nobody,
                _ => Caller::Agent(agent.clone()),
            };
        }
        if matches!(access.map(|a| &a.reads), Some(KeyReads::Refused(_))) {
            return Caller::Nobody;
        }
        return match (grants.tasks.can_read(), grants.tasks.can_write()) {
            (_, true) => Caller::Key { write: true },
            (true, _) => Caller::Key { write: false },
            _ => Caller::Nobody,
        };
    }
    if crate::http::is_owner_claims(claims, false) {
        return Caller::Owner;
    }
    let has = |s: &str| claims.scopes.iter().any(|x| x == s);
    if has("write") {
        Caller::Key { write: true }
    } else if has("read") {
        Caller::Key { write: false }
    } else {
        Caller::Nobody
    }
}

/// The class of a call, for a harness that asks before each tool.
pub fn class_of(input: &Value) -> &'static str {
    match mode(input) {
        "list" | "get" => "read",
        _ => "write_record",
    }
}

fn mode(args: &Value) -> &str {
    args.get("mode").and_then(|m| m.as_str()).unwrap_or("list")
}

/// The definition, for those who see it: its modes are the caller's.
pub fn definitions(caller: &Caller) -> Vec<Value> {
    let mut fields = json!({
        "mode": {"type": "string", "enum": caller.modes(), "description": "list (default)"},
        "id": {"type": "string", "description": "The to-do's id, as list gives it (every mode but list and add; optional with tell)"},
    });
    let mut field = |name: &str, kind: &str, what: &str| {
        fields[name] = json!({"type": kind, "description": what});
    };
    let about = match caller {
        Caller::Nobody => return Vec::new(),
        Caller::Agent(_) => {
            field(
                "result",
                "string",
                "done: what you did. not_done: what is missing, or why you can't",
            );
            field(
                "text",
                "string",
                "add: the task, in plain words. tell: what the owner should know, in a sentence or two",
            );
            field(
                "done_when",
                "string",
                "add: what done means, so it can be marked done when that is so",
            );
            field(
                "to",
                "string",
                "add: who it is for. Yourself when left out; another agent on your talk list (name or id); or \"owner\", to propose it to them",
            );
            field(
                "note",
                "string",
                "add: everything whoever does it needs to know; keep text to one short line",
            );
            field("for_agent", "string", FOR_AGENT);
            "What the owner gave you to do, and the tasks agents make. \"list\" (default) shows your open to-dos (`to_do`: the owner's words, what done means and who decides it, and `details`, the note the owner sent with one; `details_gone` means ask the owner to give it again) and the tasks you made or another agent gave you (`own`: read one with \"get\"). \"add\" makes a task: for yourself, a note of what is left for a later run, which starts nothing; for another agent, work that usually waits for the owner's OK; for the owner, a proposal they may take or dismiss. Work that one of the owner's other agents should do is suggested with `for_agent`: the owner reads it and starts it, or not. Add few: there is a limit on how many are open and made in a day. Mark yours \"done\" as soon as what done means is so, or \"not_done\" if you can't or it no longer matters. \"tell\" keeps a short message for the owner while you work, when something can't wait for your final answer (which they get anyway, with when you started and finished): use it rarely, there is a limit for each run and each day. It is kept in Hearthloom, and the owner decides whether it also reaches them elsewhere. If the owner connected you as an app: \"start\" says you are on it, \"done\" says you finished (it closes the to-do, or asks the owner to check, as they chose), \"not_done\" hands it back. If Hearthloom runs you, your to-do is finished when your run ends: begin your final answer with DONE or NOT DONE."
        }
        _ => {
            if caller.modes().contains(&"add") {
                field(
                    "text",
                    "string",
                    "add: the to-do in one short line, up to 120 characters; #tags and @[Name] mentions work",
                );
                field(
                    "note",
                    "string",
                    "add: everything longer than that line: details, steps, links. It is kept as the to-do's note",
                );
                field("for_agent", "string", FOR_AGENT);
            }
            if *caller == Caller::Owner {
                field(
                    "to",
                    "string",
                    "give: an agent's name or id (list shows them)",
                );
                field(
                    "request",
                    "string",
                    "give: what the agent should do; the to-do's own line when left out. Its note goes too, so don't repeat it",
                );
                field(
                    "done_when",
                    "string",
                    "give, and add with for_agent: what done means; with decides \"file\", the file it must leave",
                );
                fields["decides"] = json!({"type": "string", "enum": ["agent", "me", "file"],
                    "description": "give: who says it is done: the agent (default), the owner (\"me\"), or a file being there"});
                fields["with_note"] = json!({"type": "boolean",
                    "description": "give: send the to-do's note too, whole (default true). One in the owner's vault never goes; the answer says so (`note_left`)"});
                "The owner's to-do list, and the work handed to agents. \"list\" (default) shows it by whose turn it is: `mine` (the owner's to do), `with_agents` (handed over, with who has it and how it stands), `agents_own` (what agents are settling with each other) and `agents_own_tasks` (tasks agents made for themselves, for each other, or to propose to the owner; \"done\" ends one, \"take_back\" makes it the owner's) and `suggested` (work suggested for an agent, which waits for the owner; only they start it, in Hearthloom). \"get\" shows one, with its note as `details`; \"add\" adds one for the owner, and with `for_agent` only suggests it, which is the way for work an agent should do; \"done\" ticks one off; \"give\" hands one to an agent, its note with it, which waits for the owner's OK in Hearthloom before anything runs; \"take_back\" stops the agent and returns it. A to-do is asked for here and stays until it is done."
            } else {
                if caller.modes().contains(&"add") {
                    field("done_when", "string", "add with for_agent: what done means");
                }
                "The owner's to-do list. \"list\" (default) shows it by whose turn it is: `mine` (the owner's to do) and `with_agents` (someone else is on it, and how it stands). \"get\" shows one, with its note as `details` if you may read notes. With write access, \"add\" adds one for the owner and \"done\" ticks one off; work one of the owner's agents should do isn't put on the list but suggested, with `for_agent`."
            }
        }
    };
    vec![json!({
        "name": NAME,
        "description": about,
        "inputSchema": {"type": "object", "properties": fields},
    })]
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("say {key}"))
}

fn optional<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("").trim()
}

/// Who the work is suggested for; None: it isn't work for an agent.
fn for_agent_named(args: &Value) -> Result<Option<&str>> {
    match &args["for_agent"] {
        Value::Null => Ok(None),
        Value::String(name) => Ok(Some(name.trim())),
        _ => bail!("for_agent is the agent's name"),
    }
}

/// `add` with `for_agent`.
fn suggest(
    state: &AppState,
    auth: &AuthInfo,
    access: Option<&KeyAccess>,
    args: &Value,
    agent: &str,
) -> Result<Value> {
    if !matches!(optional(args, "to"), "" | "owner") {
        bail!("say for_agent or to, not both: for_agent is work the owner decides about");
    }
    let by = suggested::By::of(state, auth, access, Some(""))?;
    let work = suggested::Suggestion {
        said: Said {
            text: text(args, "text")?,
            note: optional(args, "note"),
            done_when: optional(args, "done_when"),
        },
        agent,
    };
    let made = suggested::suggest(state, &by, &[work])?;
    let mut out = suggested::answer(&made[0]);
    out["note"] = json!("suggested to the owner: nothing runs until they start it in Hearthloom");
    Ok(out)
}

/// Run it for a caller that sees it (`Nobody` never gets here).
pub fn call(
    state: &AppState,
    auth: &AuthInfo,
    access: Option<&KeyAccess>,
    caller: &Caller,
    args: &Value,
) -> Result<Value> {
    let mode = mode(args);
    if !caller.modes().contains(&mode) {
        bail!(
            "you can't use mode {mode:?} here: it's one of {}",
            caller.modes().join(", ")
        );
    }
    // a scoped key's writes an hour (/mcp skips the middleware's count)
    if class_of(args) != "read" {
        if let Some((c, g)) = auth
            .0
            .as_ref()
            .and_then(|c| c.grants.as_ref().map(|g| (c, g)))
        {
            crate::http::scoped_key_rate_ok(&c.id, g, true, false).map_err(|m| anyhow!(m))?;
        }
    }
    if let Caller::Agent(id) = caller {
        let access = access.ok_or_else(|| anyhow!("this key isn't an agent's"))?;
        if let ("add", Some(agent)) = (mode, for_agent_named(args)?) {
            return suggest(state, auth, Some(access), args, agent);
        }
        return for_agent(state, access, id, mode, args);
    }
    // as on `/v1/tasks`: a scoped key reads nothing while the vault is open
    if auth.0.as_ref().is_some_and(|c| c.grants.is_some()) && !state.store.vault_status().0 {
        bail!("scoped keys can't read while the vault is open; try again once it relocks");
    }
    let actor = crate::http::write_actor(auth, "agent:mcp".into());
    let reach = TaskReach::of(auth, access);
    match mode {
        "list" => list(state, caller, &reach),
        "get" => one(state, caller, &reach, text(args, "id")?),
        "add" => {
            if let Some(agent) = for_agent_named(args)? {
                return suggest(state, auth, access, args, agent);
            }
            let made = state.store.add_task_text(
                &actor,
                &state.home,
                &NewTask {
                    text: text(args, "text")?,
                    note: args.get("note").and_then(|n| n.as_str()),
                    ..Default::default()
                },
            )?;
            crate::bus::touch(state, "operational.changed");
            let mut out = json!({"id": made.id, "text": made.line,
                                 "added": "to the owner's to-do list"});
            if made.split {
                out["moved"] = json!(MOVED);
            }
            Ok(out)
        }
        "done" => {
            let id = text(args, "id")?;
            if *caller == Caller::Owner && is_agent_todo(id) {
                own_tasks::owner_closes(state, id, "done")?;
                return Ok(json!({"id": id, "done": true}));
            }
            // only one this caller may see
            one(state, caller, &reach, id)?;
            state.store.complete_task(&actor, &state.home, id, None)?;
            if *caller == Caller::Owner {
                handoff::ticked(state, id);
            }
            crate::bus::touch(state, "operational.changed");
            Ok(json!({"id": id, "done": true}))
        }
        "take_back" => {
            let id = text(args, "id")?;
            if is_agent_todo(id) {
                let task = own_tasks::owner_takes(state, id)?;
                return Ok(json!({"id": task, "taken_back": true}));
            }
            handoff::take_back(state, id)?;
            Ok(json!({"id": id, "taken_back": true}))
        }
        _ => {
            let id = text(args, "id")?;
            let to = text(args, "to")?;
            if to.eq_ignore_ascii_case(handoff::ASK) {
                bail!("name the agent: letting Ask choose is for the Desk (or `hearthloom task give --ask`)");
            }
            let own_words = handoff::own_words(state, id)?;
            let request = Some(optional(args, "request"))
                .filter(|r| !r.is_empty())
                .unwrap_or(&own_words);
            let card = handoff::give(
                state,
                id,
                &handoff::Give {
                    to,
                    request,
                    when: optional(args, "done_when"),
                    decides: optional(args, "decides"),
                    via: Some("a program"),
                    note: match args["with_note"] {
                        Value::Null | Value::Bool(true) => GiveNote::Unseen,
                        _ => GiveNote::LeaveOut,
                    },
                },
            )?;
            let status = &card["task"]["status"];
            let mut out = json!({"id": id, "to": card["agent"]["name"], "status": status,
            "note_sent": card["note_sent"],
            "note": if status == "refused" {
                "the owner's rules don't let this agent take it, so nothing runs"
            } else {
                "nothing runs until the owner approves it in Hearthloom"
            }});
            if let Some(why) = card["note_left"].as_str() {
                out["note_left"] = json!(why);
            }
            Ok(out)
        }
    }
}

fn for_agent(
    state: &AppState,
    access: &KeyAccess,
    id: &str,
    mode: &str,
    args: &Value,
) -> Result<Value> {
    if mode == "list" {
        return Ok(json!({"to_do": handoff::given_to(state, id)?,
                         "own": own_tasks::list_for(state, id)?}));
    }
    let agent = || {
        state
            .store
            .agent(id)?
            .ok_or_else(|| anyhow!("this key's agent doesn't live on this node"))
    };
    if mode == "add" {
        let said = Said {
            text: text(args, "text")?,
            note: optional(args, "note"),
            done_when: optional(args, "done_when"),
        };
        return own_tasks::add(state, &agent()?, said, optional(args, "to"));
    }
    if mode == "tell" {
        let what = text(args, "text")?;
        return agent_log::tell(state, &agent()?, what, optional(args, "id"));
    }
    let task = text(args, "id")?;
    if is_agent_todo(task) {
        return match mode {
            "get" => own_tasks::open_one(state, access, &agent()?, task),
            _ => own_tasks::report(state, &agent()?, task, mode, optional(args, "result")),
        };
    }
    if mode == "get" {
        return handoff::given_to(state, id)?
            .into_iter()
            .find(|t| t["id"] == task)
            .ok_or_else(|| {
                anyhow!("no open task {task} is yours (list shows what you were given)")
            });
    }
    handoff::report(state, &agent()?, task, mode, optional(args, "result"))
}

/// A to-do as this caller may see it: a key learns that an agent has it and
/// how it stands, never which agent or what it said.
fn row(caller: &Caller, task: &TaskRow, with: &Value) -> Value {
    let text = hearthloom_core::store::task_line(&task.description);
    let mut out = json!({"id": task.id, "text": text, "tags": task.tags,
                         "due": task.remind_at, "repeats": task.frequency, "status": task.status});
    if !with.is_null() && with["state"] != "taken_back" {
        out["with_agent"] = if *caller == Caller::Owner {
            json!({"agent": with["agent"], "state": with["state"], "since": with["at"],
                   "done_when": with["done"]["when"], "note": with["note"], "steps": with["steps"]})
        } else {
            json!({"state": with["state"]})
        };
    }
    out
}

/// A task an agent made, or work suggested for one, for the owner's model:
/// what its writer wrote is fenced (the name of an agent there is none of too).
fn made_by_agent(task: &Value) -> Value {
    let mut out = task.clone();
    let unknown = task["kind"] == "job" && task["agent_id"].is_null();
    let fields = ["what", "details", "done_when", "note"];
    for field in fields.into_iter().chain(unknown.then_some("agent")) {
        if let Some(words) = task[field].as_str().filter(|w| !w.is_empty()) {
            let words = crate::fence::outside(words, &["message"]);
            out[field] = json!(format!("<message>\n{words}\n</message>"));
        }
    }
    out
}

/// What a to-do says beyond its line, for a model: words the owner didn't
/// write are fenced, as an agent's are.
fn details(state: &AppState, reach: &TaskReach, task: &TaskRow, out: &mut Value) -> Result<()> {
    let words = reach.words(state, task)?;
    let note = match words.note {
        TaskNote::Here(note) => {
            out["details_by"] = json!(note.writer.says());
            Some(if note.writer == NoteWriter::Owner {
                note.text
            } else {
                let text = crate::fence::outside(&note.text, &["message"]);
                format!("<message>\n{text}\n</message>")
            })
        }
        TaskNote::Hidden if reach.owner => {
            out["details_gone"] = json!("its note is in the owner's vault");
            None
        }
        TaskNote::Missing if reach.owner => {
            out["details_gone"] = json!("its note isn't on this computer yet");
            None
        }
        _ => None,
    };
    let said: Vec<String> = [words.rest, note].into_iter().flatten().collect();
    if !said.is_empty() {
        out["details"] = json!(said.join("\n\n"));
    }
    Ok(())
}

fn one(state: &AppState, caller: &Caller, reach: &TaskReach, id: &str) -> Result<Value> {
    if *caller == Caller::Owner && is_agent_todo(id) {
        if let Ok(waiting) = suggested::whole(state, id) {
            return Ok(made_by_agent(&waiting));
        }
    }
    let view = handoff::view(state)?;
    if *caller == Caller::Owner && is_agent_todo(id) {
        return ["own_tasks", "own_ended"]
            .iter()
            .filter_map(|part| view[*part].as_array())
            .flatten()
            .find(|t| t["id"] == id)
            .map(made_by_agent)
            .ok_or_else(|| anyhow!("no such to-do: {id}"));
    }
    let task = state
        .store
        .task(id)?
        .ok_or_else(|| anyhow!("no such to-do: {id}"))?;
    let mut out = row(caller, &task, &view["tasks"][id]);
    details(state, reach, &task, &mut out)?;
    Ok(out)
}

fn list(state: &AppState, caller: &Caller, reach: &TaskReach) -> Result<Value> {
    let view = handoff::view(state)?;
    let open = state.store.list_tasks(Some("open"), 500)?;
    let (with, mine): (Vec<_>, Vec<_>) = open
        .iter()
        .partition(|t| view["tasks"][&t.id]["side"] == "agent");
    let marks = reach.marks(state, &open)?;
    let rows = |tasks: &[&TaskRow]| -> Vec<Value> {
        tasks
            .iter()
            .take(LISTED)
            .map(|t| {
                let mut out = row(caller, t, &view["tasks"][&t.id]);
                if !marks[&t.id].is_null() {
                    out["has_note"] = json!(true);
                }
                out
            })
            .collect()
    };
    let mut out = json!({
        "mine": rows(&mine), "with_agents": rows(&with),
        "counts": {"mine": mine.len(), "with_agents": with.len()},
    });
    if *caller == Caller::Owner {
        // work asked of agents that isn't a to-do (through Ask, a schedule)
        out["other_work"] = view["other"].clone();
        out["agents_own"] = view["own"].clone();
        out["agents_own_tasks"] = view["own_tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .take(LISTED)
            .map(made_by_agent)
            .collect();
        let waiting = suggested::waiting(state)?;
        out["suggested"] = waiting.iter().take(LISTED).map(made_by_agent).collect();
        out["finished_lately"] = view["finished"].clone();
        out["agents"] = view["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["pull"] != json!(true))
            .map(|a| json!({"name": a["name"], "role": a["role"], "cannot": a["cannot"]}))
            .collect();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearthloom_core::store::{Access, ApiKeyClaims, KeyGrants};

    /// An agent's key made before its grants named the agent is still that
    /// agent's: it never reads the owner's list with its tasks grant.
    #[test]
    fn test_an_older_agent_key_is_its_agents() {
        let grants = KeyGrants {
            tasks: Access::Read,
            ..Default::default()
        };
        let auth = AuthInfo(Some(ApiKeyClaims {
            grants: Some(grants),
            id: "k".into(),
            name: "k".into(),
            scopes: vec![],
        }));
        let access = |agent: Option<&str>, reads| KeyAccess {
            agent: agent.map(String::from),
            reads,
            live: Default::default(),
        };
        let its = access(Some("ag_1"), KeyReads::Unlimited);
        assert_eq!(caller(&auth, Some(&its)), Caller::Agent("ag_1".into()));
        let stopped = access(Some("ag_1"), KeyReads::Refused("stopped".into()));
        assert_eq!(caller(&auth, Some(&stopped)), Caller::Nobody);
        let plain = access(None, KeyReads::Unlimited);
        assert_eq!(caller(&auth, Some(&plain)), Caller::Key { write: false });
    }
}
