//! Tasks agents make (v86, own_tasks.rs).

use hearthloom_core::store::{AgentIn, Clearance, OPEN_TODOS, TODO_OWNER};
use serde_json::{json, Value};

use super::order_tests::{new_agent, owner, state};
use super::own_tasks::{
    add, asked_by, list_for, may_still_go, open_one, owner_closes, owner_takes, report, settle,
};
use super::*;

const CLASSES: &[&str] = &[
    "read",
    "write_record",
    "communicate",
    "schedule",
    "spend",
    "files",
    "web",
    "friends",
    "other",
];

/// Every class of action in one mode, for one agent or `global`.
fn policy(state: &AppState, whose: &str, mode: &str) {
    let modes: serde_json::Map<String, Value> = CLASSES
        .iter()
        .map(|c| (c.to_string(), json!(mode)))
        .collect();
    state
        .store
        .set_policy(&owner(), whose, &json!({ "modes": modes }))
        .unwrap();
}

/// It reads everything but the vault, and may write to these.
fn talks(state: &AppState, agent: &AgentRow, to: &[&AgentRow]) {
    let clearance = Clearance {
        talk: to.iter().map(|a| a.id.clone()).collect(),
        ..Clearance::all()
    };
    state
        .store
        .agent_clearance_set(&owner(), &agent.id, &clearance)
        .unwrap();
}

fn app(state: &AppState, name: &str) -> AgentRow {
    let agent = state
        .store
        .save_agent(
            &owner(),
            None,
            &AgentIn {
                name: name.into(),
                harness: "connection".into(),
                config: json!({}),
                enabled: Some(true),
            },
        )
        .unwrap();
    publish_all(state);
    agent
}

/// Maker and Hand, each allowed to write to the other.
fn pair(state: &AppState) -> (AgentRow, AgentRow) {
    let maker = new_agent(state, "Maker", json!({}));
    let hand = new_agent(state, "Hand", json!({}));
    talks(state, &maker, &[&hand]);
    talks(state, &hand, &[&maker]);
    (maker, hand)
}

fn made(out: anyhow::Result<Value>) -> String {
    out.unwrap()["id"].as_str().unwrap().to_string()
}

fn refused(out: anyhow::Result<Value>) -> String {
    format!("{:#}", out.unwrap_err())
}

fn desk(state: &AppState) -> Value {
    handoff::view(state).unwrap()
}

fn on_desk(state: &AppState, id: &str) -> Value {
    let view = desk(state);
    let rows = view["own_tasks"].as_array().unwrap();
    rows.iter()
        .find(|t| t["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn how(state: &AppState, id: &str) -> String {
    state.store.agent_todo(id).unwrap().unwrap().status
}

fn job(state: &AppState, id: &str) -> AgentTaskRow {
    let job = state.store.agent_todo(id).unwrap().unwrap().job.unwrap();
    state.store.agent_task(&job).unwrap().unwrap()
}

fn runs(state: &AppState, job: &str) {
    state
        .store
        .start_agent_task_run(&owner(), job, "claude_code", None, None)
        .unwrap();
}

fn ends(state: &AppState, job: &str, status: &str, said: &str) {
    state
        .store
        .set_agent_task_status(&owner(), job, status, Some(said), None, None)
        .unwrap();
    settle(state);
}

fn access(agent: &AgentRow) -> clearance::KeyAccess {
    clearance::KeyAccess {
        agent: Some(agent.id.clone()),
        reads: clearance::KeyReads::Unlimited,
        live: Default::default(),
    }
}

fn open_tasks(state: &AppState) -> Vec<String> {
    let rows = state.store.list_tasks(Some("open"), 50).unwrap();
    rows.into_iter().map(|t| t.description).collect()
}

/// A NOTE TO ITSELF starts nothing, is on the Desk under Agents' own alone,
/// is there for its next run, and closes on its own word.
#[tokio::test]
async fn test_a_note_to_itself_starts_nothing_and_closes_on_its_word() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    let id = made(add(&state, &maker, "Check the links", "all answer", ""));
    assert!(state.store.agent_tasks(10, true).unwrap().is_empty());
    assert!(open_tasks(&state).is_empty(), "never the owner's list");
    let row = on_desk(&state, &id);
    assert_eq!(
        (&row["kind"], &row["state"]),
        (&json!("note"), &json!("to_do"))
    );
    assert_eq!(
        (&row["by"], &row["for"]),
        (&json!("Maker"), &json!("Maker"))
    );
    let view = desk(&state);
    assert_eq!(view["tasks"], json!({}));
    assert_eq!(view["other"], json!([]));

    // its list says it is there, never its words: those come fenced
    let list = json!(list_for(&state, &maker.id).unwrap());
    assert_eq!(list[0]["id"], json!(id));
    assert!(!list.to_string().contains("links"), "{list}");
    let text = open_one(&state, &access(&maker), &maker, &id).unwrap()["text"].clone();
    let text = text.as_str().unwrap();
    assert!(text.starts_with("<message>\n") && text.contains("all answer"));

    // another agent neither sees nor ends it
    assert!(list_for(&state, &hand.id).unwrap().is_empty());
    assert!(open_one(&state, &access(&hand), &hand, &id).is_err());
    assert!(report(&state, &hand, &id, "done", "mine").is_err());
    assert_eq!(how(&state, &id), "open");

    report(&state, &maker, &id, "start", "").unwrap();
    assert_eq!(on_desk(&state, &id)["state"], "picked_up");
    report(&state, &maker, &id, "done", "").unwrap();
    assert_eq!(how(&state, &id), "done");
    assert!(report(&state, &maker, &id, "done", "").is_err());
    assert!(list_for(&state, &maker.id).unwrap().is_empty());
}

/// FINISHED ONES are a line per agent, however many, and none stays listed.
#[tokio::test]
async fn test_finished_ones_are_one_line_per_agent() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    for (agent, mode) in [
        (&maker, "done"),
        (&maker, "done"),
        (&maker, "not_done"),
        (&hand, "done"),
    ] {
        let id = made(add(&state, agent, "A step", "", ""));
        report(&state, agent, &id, mode, "").unwrap();
    }
    // what the owner ended isn't news to them
    let id = made(add(&state, &maker, "A step", "", ""));
    owner_closes(&state, &id, "stopped").unwrap();
    let view = desk(&state);
    assert_eq!(view["own_tasks"], json!([]));
    let lines = view["own_finished"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let line = lines.iter().find(|l| l["agent"] == "Maker").unwrap();
    assert_eq!(
        (&line["done"], &line["not_done"]),
        (&json!(2), &json!(1)),
        "{line}"
    );
    assert_eq!(view["own_ended"].as_array().unwrap().len(), 5);
}

/// A PROPOSAL is the owner's only when they take it.
#[tokio::test]
async fn test_a_proposal_is_the_owners_only_when_taken() {
    let (state, _tmp) = state();
    let (maker, _) = pair(&state);
    let id = made(add(&state, &maker, "Renew the domain", "", "owner"));
    assert!(open_tasks(&state).is_empty());
    assert_eq!(on_desk(&state, &id)["kind"], "proposal");
    let task = owner_takes(&state, &id).unwrap();
    assert_eq!(open_tasks(&state), vec!["Renew the domain".to_string()]);
    assert!(state.store.task(&task).unwrap().is_some());
    assert_eq!(how(&state, &id), "taken");
    assert!(owner_takes(&state, &id).is_err(), "once");

    let no = made(add(&state, &maker, "Buy a boat", "", TODO_OWNER));
    owner_closes(&state, &no, "stopped").unwrap();
    assert_eq!(open_tasks(&state).len(), 1);
}

/// WORK FOR ANOTHER AGENT: tainted and labelled as an agent's words, none of
/// them the owner's, so it waits for the owner though both agents may do
/// anything. What the other then did is a word on the maker's list.
#[tokio::test]
async fn test_work_for_another_agent_waits_and_carries_whose_words_they_are() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    policy(&state, "global", "auto");
    let id = made(add(&state, &maker, "Draft the summary", "a page", "Hand"));
    let work = job(&state, &id);
    assert_eq!(on_desk(&state, &id)["state"], "needs_you");
    assert_eq!(work.status, "proposed");
    assert_eq!(work.agent_id.as_deref(), Some(hand.id.as_str()));
    assert!(work.tainted.is_some() && !work.brief_labels.is_empty());
    assert_eq!(asked_by(&work), Some(maker.id.as_str()));
    assert!(!work.request.contains("summary"), "{}", work.request);
    assert!(work.brief.contains("<message>\n"), "{}", work.brief);
    let view = desk(&state);
    assert_eq!(view["other"], json!([]), "listed once");
    assert!(open_tasks(&state).is_empty());

    // while it waits the other can't be made to; the owner lets it go
    let ask = state.store.task_approvals(&work.id).unwrap()[0]["id"].clone();
    decide_approval(&state, ask.as_str().unwrap(), true, "human:test").unwrap();
    runs(&state, &work.id);
    let early = report(&state, &maker, &id, "done", "").unwrap_err();
    assert!(early.to_string().contains("working on it"), "{early}");
    ends(&state, &work.id, "done", "NOT DONE: the file isn't there");
    assert_eq!(how(&state, &id), "not_done");
    let list = json!(list_for(&state, &maker.id).unwrap());
    assert_eq!(list[0]["state"], "not_done");
    assert!(!list.to_string().contains("file"), "no words: {list}");
    let lines = desk(&state)["own_finished"].clone();
    assert_eq!(lines[0]["agent"], "Hand");
    assert_eq!(lines[0]["jobs"], json!([work.id]));

    // a run that ends without saying DONE finished nothing
    let id = made(add(&state, &maker, "Draft another", "", "Hand"));
    ends(
        &state,
        &job(&state, &id).id,
        "done",
        "Which file do you mean?",
    );
    assert_eq!(how(&state, &id), "not_done");
}

/// ONLY WHERE THE RULES BETWEEN AGENTS LET IT: a name off the talk list and
/// one that doesn't exist read the same; never Ask or a connected app; and
/// not once a clearance changed.
#[tokio::test]
async fn test_work_for_another_agent_needs_its_rules() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    let third = new_agent(&state, "Third", json!({}));
    let chat = app(&state, "Chat");
    talks(&state, &maker, &[&hand, &chat]);
    let unlisted = refused(add(&state, &maker, "x y", "", "Third"));
    let unknown = refused(add(&state, &maker, "x y", "", "Nobody"));
    assert_eq!(
        unlisted.replace("Third", "?"),
        unknown.replace("Nobody", "?")
    );
    assert!(refused(add(&state, &maker, "x y", "", &third.id)).contains("talk list"));
    assert!(refused(add(&state, &maker, "x y", "", "Ask")).contains("Ask"));
    assert!(refused(add(&state, &maker, "x y", "", "Chat")).contains("only the owner"));

    let id = made(add(&state, &maker, "Go on", "", "Hand"));
    let work = job(&state, &id);
    may_still_go(&state, &hand, &work).unwrap();
    talks(&state, &maker, &[]);
    assert!(may_still_go(&state, &hand, &work).is_err());

    // the other's own rules decide it
    talks(&state, &maker, &[&hand]);
    policy(&state, &hand.id, "never");
    let id = made(add(&state, &maker, "Go on", "", "Hand"));
    assert_eq!(job(&state, &id).status, "refused");
    assert_eq!(how(&state, &id), "refused");
    // and the maker's: work for others is a message, a note is a write
    policy(&state, &hand.id, "auto");
    policy(&state, &maker.id, "never");
    assert!(add(&state, &maker, "Go on", "", "Hand").is_err());
    assert!(add(&state, &maker, "Go on", "", "").is_err());
}

/// A STOPPED AGENT makes and ends none, and is given none.
#[tokio::test]
async fn test_a_stopped_agent_makes_and_is_given_none() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    let id = made(add(&state, &maker, "Later", "", ""));
    let stop = |a: &AgentRow| {
        state
            .store
            .agent_stop_set(&owner(), &a.id, true, "test")
            .unwrap()
    };
    stop(&hand);
    assert!(refused(add(&state, &maker, "Go on", "", "Hand")).contains("can't take work"));
    stop(&maker);
    assert!(refused(add(&state, &maker, "Go on", "", "")).contains("stopped"));
    assert!(refused(report(&state, &maker, &id, "done", "")).contains("stopped"));
    assert_eq!(how(&state, &id), "open");
}

/// A CONNECTED APP keeps its own and proposes; what it asks of another agent
/// waits for the owner whatever the rules say, the taint switch included.
#[tokio::test]
async fn test_what_a_connected_app_asks_of_an_agent_always_waits() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let maker = new_agent(&state, "Maker", json!({}));
    let chat = app(&state, "Chat");
    talks(&state, &chat, &[&hand]);
    talks(&state, &maker, &[&hand]);
    talks(&state, &hand, &[]);
    let modes: serde_json::Map<String, Value> = CLASSES
        .iter()
        .map(|c| (c.to_string(), json!("auto")))
        .collect();
    state
        .store
        .set_policy(
            &owner(),
            "global",
            &json!({"modes": modes, "taint_guard": false}),
        )
        .unwrap();
    // the owner turned the taint rule off: an agent Hearthloom runs may pass
    // work on
    let theirs = made(add(&state, &maker, "Go on", "", "Hand"));
    assert_eq!(on_desk(&state, &theirs)["state"], "queued");
    // a connected app never
    let asked = made(add(&state, &chat, "Go on", "", "Hand"));
    assert_eq!(on_desk(&state, &asked)["state"], "needs_you");
    assert_eq!(job(&state, &asked).status, "proposed");
    let note = made(add(&state, &chat, "Look again", "", ""));
    report(&state, &chat, &note, "done", "").unwrap();
    made(add(&state, &chat, "Call the bank", "", "owner"));
}

/// NO CHAINS WITHOUT END, and few at a time: the caps are met through the
/// tool's own path.
#[tokio::test]
async fn test_tasks_go_two_deep_and_few_at_a_time() {
    let (state, _tmp) = state();
    let (maker, hand) = pair(&state);
    let first = made(add(&state, &maker, "One", "", "Hand"));
    runs(&state, &job(&state, &first).id);
    let second = made(add(&state, &hand, "Two", "", "Maker"));
    assert_eq!(state.store.agent_todo(&second).unwrap().unwrap().depth, 2);
    runs(&state, &job(&state, &second).id);
    for to in ["", "Hand", "owner"] {
        let why = refused(add(&state, &maker, "Three", "", to));
        assert!(why.contains("2 deep"), "{why}");
    }
    ends(&state, &job(&state, &second).id, "done", "DONE");
    ends(&state, &job(&state, &first).id, "done", "DONE");
    for n in 0..OPEN_TODOS {
        made(add(&state, &maker, &format!("Note {n}"), "", ""));
    }
    let why = refused(add(&state, &maker, "One more", "", ""));
    assert!(why.contains("open tasks"), "{why}");
    made(add(&state, &hand, "Its own", "", ""));
}

/// THE OWNER ENDS ANY: work under way stops; taken, it is on their list.
#[tokio::test]
async fn test_the_owner_ends_or_takes_any() {
    let (state, _tmp) = state();
    let (maker, _) = pair(&state);
    let id = made(add(&state, &maker, "Go on", "", "Hand"));
    let work = job(&state, &id);
    owner_closes(&state, &id, "stopped").unwrap();
    let status = |id: &str| state.store.agent_task(id).unwrap().unwrap().status;
    assert_eq!(status(&work.id), "cancelled");
    let id = made(add(&state, &maker, "Sort the photos", "by year", "Hand"));
    let work = job(&state, &id);
    owner_takes(&state, &id).unwrap();
    assert_eq!(status(&work.id), "cancelled");
    assert_eq!(
        open_tasks(&state),
        vec!["Sort the photos (done when: by year)".to_string()]
    );
    // its maker may withdraw one that hasn't begun
    let id = made(add(&state, &maker, "Go on", "", "Hand"));
    report(&state, &maker, &id, "not_done", "").unwrap();
    assert_eq!(how(&state, &id), "stopped");
    assert_eq!(status(&job(&state, &id).id), "cancelled");
}

/// FROM A RUN BORN OF THE VAULT: shown with the vault open, taken into the
/// vault, and never handed on.
#[tokio::test]
async fn test_what_came_of_the_vault_shows_only_with_it_open() {
    let (state, _tmp) = state();
    let (maker, _) = pair(&state);
    let run = state
        .store
        .create_agent_task(&owner(), None, Some(&maker.id), "r", "b", &[], None, true)
        .unwrap();
    runs(&state, &run.id);
    assert!(refused(add(&state, &maker, "Go on", "", "Hand")).contains("vault"));
    let id = made(add(&state, &maker, "Book the clinic", "", "owner"));
    assert!(on_desk(&state, &id).is_null());
    assert!(!desk(&state).to_string().contains("clinic"));
    assert!(owner_closes(&state, &id, "stopped").is_err());
    let _me = hearthloom_core::store::enter_viewer("key:own-tasks-test");
    state.store.vault_unlock(5);
    assert_eq!(on_desk(&state, &id)["what"], "Book the clinic");
    let task = owner_takes(&state, &id).unwrap();
    assert_eq!(state.store.task(&task).unwrap().unwrap().scope, "private");
}
