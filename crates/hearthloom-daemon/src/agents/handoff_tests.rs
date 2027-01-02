//! A to-do handed to an agent (v85, handoff.rs).

use serde_json::{json, Value};

use super::handoff::{
    ask_begins, ask_ended, choosing, given_to, report, settle, take_back, ticked, view, Give,
};
use super::order_tests::{new_agent, owner, state};
use super::*;

/// The Desk's plain hand-over: the owner's words, no "done when".
fn give(state: &AppState, id: &str, to: &str, request: &str) -> anyhow::Result<Value> {
    super::handoff::give(state, id, &plain(to, request))
}

fn plain<'a>(to: &'a str, request: &'a str) -> Give<'a> {
    Give {
        to,
        request,
        ..Default::default()
    }
}

/// End a run as its agent would, saying `said`.
fn ends(state: &AppState, job: &str, said: &str) {
    state
        .store
        .set_agent_task_status(&owner(), job, "done", Some(said), None, None)
        .unwrap();
}

fn stands(state: &AppState, id: &str) -> (String, String) {
    let row = &view(state).unwrap()["tasks"][id];
    let word = |k: &str| row[k].as_str().unwrap_or("").to_string();
    (word("state"), word("side"))
}

fn status(state: &AppState, id: &str) -> String {
    state.store.task(id).unwrap().unwrap().status
}

fn todo(state: &AppState, text: &str) -> String {
    state
        .store
        .add_task(
            &owner(),
            "plain",
            text,
            None,
            None,
            "one-time",
            "personal",
            None,
            None,
            &[],
        )
        .unwrap()
}

/// The agent the owner chose gets the owner's words through the usual
/// dispatch decision; the to-do says who has it, stays open, and can't be
/// given twice while it is under way.
#[tokio::test]
async fn test_a_to_do_goes_to_the_agent_the_owner_chose() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    new_agent(&state, "Other", json!({}));
    let id = todo(&state, "Compare the two quotes");
    assert!(view(&state).unwrap()["last"].is_null());
    let card = give(&state, &id, &hand.id, "Compare the two quotes. Be brief.").unwrap();
    let job = card["task"]["id"].as_str().unwrap();
    let kept = state.store.agent_task(job).unwrap().unwrap();
    assert_eq!(kept.agent_id.as_deref(), Some(hand.id.as_str()));
    assert_eq!(kept.request, "Compare the two quotes. Be brief.");
    assert!(kept.brief.starts_with("Compare the two quotes. Be brief."));
    assert!(kept.brief.contains("NOT DONE"), "{}", kept.brief);
    assert!(kept.tainted.is_none() && kept.ask_id.is_none());
    assert_ne!(kept.status, "refused");

    let now = view(&state).unwrap();
    assert_eq!(now["last"], json!(hand.id));
    assert_eq!(now["tasks"][&id]["agent"], "Hand");
    assert_eq!(now["tasks"][&id]["job"], job);
    let again = give(&state, &id, "Other", "again").unwrap_err();
    assert!(again.to_string().contains("already with Hand"), "{again}");

    // the agent says it couldn't: it is the owner's again, and may be given on
    ends(&state, job, "**NOT DONE** - the second quote is missing");
    assert_eq!(settle(&state), 0);
    assert_eq!(stands(&state, &id), ("not_done".into(), "me".into()));
    give(&state, &id, "other", "and again").unwrap();
    assert_eq!(view(&state).unwrap()["tasks"][&id]["agent"], "Other");
}

/// The agent's rules decide a Desk hand-over as they do any other: one that
/// must ask first waits for the owner.
#[tokio::test]
async fn test_a_handed_over_to_do_meets_the_agents_rules() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Tidy the notes");
    state
        .store
        .set_policy(&owner(), &hand.id, &json!({"modes": {"read": "ask"}}))
        .unwrap();
    give(&state, &id, "Hand", "Tidy the notes").unwrap();
    assert_eq!(view(&state).unwrap()["tasks"][&id]["state"], "needs_you");
}

/// A stopped agent takes nothing, nor does a finished to-do go anywhere, and
/// a refusal leaves no agent task and no trace on the to-do.
#[tokio::test]
async fn test_what_cannot_be_handed_over_is_refused_and_leaves_nothing() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Tidy the notes");
    for (to, words) in [("Nobody", "x"), ("Hand", "  "), ("Hand", &"x".repeat(4001))] {
        assert!(give(&state, &id, to, words).is_err());
    }
    supervision::stop(&state, &hand, "", &owner()).unwrap();
    let refused = give(&state, &id, "Hand", "Tidy the notes").unwrap_err();
    assert!(refused.to_string().contains("Stopped"), "{refused}");
    let now = view(&state).unwrap();
    assert!(now["agents"][0]["cannot"].is_string());
    assert_eq!(now["tasks"], json!({}));
    assert!(state.store.agent_tasks(10, true).unwrap().is_empty());
    // no AI provider here: Ask can't choose, and says why
    assert!(now["ask"]["cannot"].is_string());
    assert!(ask_begins(&state, &id, &plain("ask", "Tidy the notes")).is_err());
}

/// Ask's choice is remembered as Ask's, whatever came of it, and an ask that
/// answered instead of handing on leaves the to-do free to give again.
#[tokio::test]
async fn test_what_ask_chose_is_kept_on_the_to_do() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Compare the two quotes");
    let ask = || {
        choosing(&state, &id, &plain("ask", "Compare them"))
            .unwrap()
            .turn
    };
    let turn = ask();
    assert_eq!(stands(&state, &id), ("choosing".into(), "agent".into()));
    ask_ended(&state, &id, &turn, Some("ask_1"), None, true);
    let now = view(&state).unwrap();
    assert_eq!(now["last"], "ask");
    assert_eq!(now["tasks"][&id]["state"], "answered");
    assert_eq!(now["tasks"][&id]["ask_id"], "ask_1");
    let started = |what: &str| {
        let made = state
            .store
            .create_agent_task(&owner(), None, Some(&hand.id), what, what, &[], None, false)
            .unwrap();
        made.id
    };
    let turn = ask();
    let job = started("chosen");
    ask_ended(&state, &id, &turn, Some("ask_2"), Some(&job), true);
    let now = view(&state).unwrap();
    assert_eq!(now["last"], "ask");
    assert_eq!(now["tasks"][&id]["agent_id"], json!(hand.id));
    take_back(&state, &id).unwrap();

    // an answer that comes too late changes nothing, and what it started is
    // stopped: the to-do was given to someone else, or finished, meanwhile
    let stopped = |job: &str| state.store.agent_task(job).unwrap().unwrap().status == "cancelled";
    let turn = ask();
    take_back(&state, &id).unwrap();
    let card = give(&state, &id, "Hand", "Do it now").unwrap();
    let late = started("late");
    ask_ended(&state, &id, &turn, Some("ask_3"), Some(&late), true);
    assert!(stopped(&late));
    assert_eq!(
        view(&state).unwrap()["tasks"][&id]["job"],
        card["task"]["id"]
    );
    take_back(&state, &id).unwrap();
    let turn = ask();
    let actor = owner();
    state
        .store
        .complete_task(&actor, &state.home, &id, None)
        .unwrap();
    let late = started("later");
    ask_ended(&state, &id, &turn, Some("ask_4"), Some(&late), true);
    assert!(stopped(&late));
}

/// A run that ended without saying DONE did not say it was done: the owner
/// looks, and nothing closes by itself.
#[tokio::test]
async fn test_only_a_run_that_says_done_closes_a_to_do() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    for (said, after) in [
        ("Which file did you mean?", "check"),
        ("", "check"),
        ("Status: NOT DONE", "check"),
        ("Donething", "check"),
        ("Not done: no access", "not_done"),
    ] {
        let id = todo(&state, "Compare the two quotes");
        let card = give(&state, &id, "Hand", "Compare them").unwrap();
        ends(&state, card["task"]["id"].as_str().unwrap(), said);
        assert_eq!(settle(&state), 0, "{said:?}");
        assert_eq!(stands(&state, &id), (after.into(), "me".into()), "{said:?}");
    }
}

/// THE OWNER'S TICK ENDS IT: an agent still at it is stopped, and what the
/// owner reopens stays open, whoever finished it and whatever the run said.
#[tokio::test]
async fn test_a_to_do_the_owner_ticks_off_stops_its_agent_and_reopens_for_good() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    let tick = |id: &str| {
        state
            .store
            .complete_task(&owner(), &state.home, id, None)
            .unwrap();
        ticked(&state, id);
    };
    let id = todo(&state, "Under way");
    let card = give(&state, &id, "Hand", "Do it").unwrap();
    tick(&id);
    let job = card["task"]["id"].as_str().unwrap();
    let job = state.store.agent_task(job).unwrap().unwrap();
    assert_eq!(job.status, "cancelled");
    state.store.uncomplete_task(&owner(), &id).unwrap();
    assert_eq!(stands(&state, &id), ("reopened".into(), "me".into()));

    let id = todo(&state, "Finished, not closed yet");
    let card = give(&state, &id, "Hand", "Do it").unwrap();
    ends(&state, card["task"]["id"].as_str().unwrap(), "DONE");
    tick(&id);
    state.store.uncomplete_task(&owner(), &id).unwrap();
    assert_eq!(settle(&state), 0);
    assert_eq!(status(&state, &id), "open");
    // and it can go to an agent again
    give(&state, &id, "Hand", "Once more").unwrap();
    assert_eq!(stands(&state, &id).1, "agent");
}

/// WHAT AN AGENT FINISHED CLOSES ITSELF, on its own word, once; the memory it
/// leaves says whose word it was and isn't filed as the owner's; and what the
/// owner reopens stays open.
#[tokio::test]
async fn test_a_finished_to_do_closes_itself_and_can_be_reopened() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Compare the two quotes");
    let card = give(&state, &id, "Hand", "Compare them").unwrap();
    let job = card["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(stands(&state, &id).1, "agent");
    ends(&state, &job, "DONE. The first is cheaper.");
    assert_eq!(stands(&state, &id), ("done".into(), "agent".into()));
    assert_eq!((settle(&state), settle(&state)), (1, 0));
    assert_eq!(status(&state, &id), "done");
    let now = view(&state).unwrap();
    assert!(now["tasks"][&id].is_null());
    assert_eq!(now["finished"][0]["id"], json!(id));
    assert_eq!(now["finished"][0]["how"], "said");
    let left: Vec<_> = state
        .store
        .recent_episodes(20)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "task_done")
        .collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].trust, "agent");
    let body = state.store.episode_body(&left[0].id).unwrap();
    let body = body
        .or_else(|| state.home.read_raw(left[0].content_ref.as_deref()?))
        .unwrap();
    assert!(body.contains("its own word; not checked"), "{body}");

    state.store.uncomplete_task(&owner(), &id).unwrap();
    assert_eq!(stands(&state, &id), ("reopened".into(), "me".into()));
    assert_eq!(settle(&state), 0);
    assert_eq!(status(&state, &id), "open");
}

/// "I'll check it": the run's end closes nothing; the owner's yes does, a no
/// hands it back, and ticking it off answers the question.
#[tokio::test]
async fn test_a_to_do_the_owner_checks_waits_for_the_owner() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    let mine = |id: &str| {
        let g = Give {
            when: "Both prices are in it",
            decides: "me",
            ..plain("Hand", "Compare them")
        };
        let card = super::handoff::give(&state, id, &g).unwrap();
        let job = card["task"]["id"].as_str().unwrap().to_string();
        ends(&state, &job, "DONE");
        assert_eq!(settle(&state), 0);
        assert_eq!(stands(&state, id), ("check".into(), "me".into()));
        job
    };
    let yes = todo(&state, "one");
    let job = mine(&yes);
    checks::answer(&state, &owner(), &job, 0, true, "").unwrap();
    assert_eq!(settle(&state), 1);
    assert_eq!(status(&state, &yes), "done");
    let no = todo(&state, "two");
    let job = mine(&no);
    checks::answer(&state, &owner(), &job, 0, false, "").unwrap();
    assert_eq!(settle(&state), 0);
    assert_eq!(stands(&state, &no), ("not_yet".into(), "me".into()));
    let ticks = todo(&state, "three");
    let job = mine(&ticks);
    ticked(&state, &ticks);
    assert_eq!(
        state.store.task_checks(&job).unwrap().verdict(),
        Some("passed")
    );
}

/// A file that must be there: never the agent's word for it.
#[tokio::test]
async fn test_a_file_check_closes_only_when_it_passes() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Write the summary");
    let file = |when| Give {
        when,
        decides: "file",
        ..plain("Hand", "Write it")
    };
    assert!(super::handoff::give(&state, &id, &file("")).is_err());
    assert!(super::handoff::give(&state, &id, &file("../out.md")).is_err());
    assert!(state.store.agent_tasks(10, true).unwrap().is_empty());
    let card = super::handoff::give(&state, &id, &file("summary.md")).unwrap();
    let job = card["task"]["id"].as_str().unwrap().to_string();
    ends(&state, &job, "DONE");
    assert_eq!(settle(&state), 0, "not looked at yet");
    assert_eq!(stands(&state, &id).1, "agent");
    let hearthloom = Actor::new("system:checks");
    state
        .store
        .answer_task_check(&hearthloom, &job, 0, Some(false), "it isn't there")
        .unwrap();
    assert_eq!(settle(&state), 0);
    assert_eq!(stands(&state, &id), ("unproven".into(), "me".into()));
}

/// Taken back: the run stops, and the to-do is the owner's again. Given again,
/// it still names every run it was given for.
#[tokio::test]
async fn test_a_to_do_can_be_taken_back() {
    let (state, _tmp) = state();
    new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Tidy the notes");
    assert!(take_back(&state, &id).is_err());
    let card = give(&state, &id, "Hand", "Tidy the notes").unwrap();
    take_back(&state, &id).unwrap();
    let job = card["task"]["id"].as_str().unwrap();
    assert_eq!(
        state.store.agent_task(job).unwrap().unwrap().status,
        "cancelled"
    );
    assert_eq!(stands(&state, &id).1, "me");
    let earlier = || state.store.task_handoff(&id).unwrap().unwrap()["earlier"].clone();
    assert_eq!(earlier(), json!([job]));
    let card = give(&state, &id, "Hand", "Tidy them now").unwrap();
    assert_eq!(earlier(), json!([job]));
    let second = card["task"]["id"].as_str().unwrap();
    ends(&state, second, "NOT DONE. The notes are open elsewhere.");
    give(&state, &id, "Hand", "Tidy them tomorrow").unwrap();
    let mut both = [job, second];
    both.sort();
    assert_eq!(earlier(), json!(both));
}

/// WORDS A PROGRAM HANDED OVER wait for the owner even where the agent may do
/// anything, and don't become the Desk's default.
#[tokio::test]
async fn test_a_hand_over_through_mcp_always_waits_for_the_owner() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let modes: serde_json::Map<String, Value> = [
        "read",
        "write_record",
        "communicate",
        "schedule",
        "spend",
        "files",
        "web",
        "friends",
        "other",
    ]
    .iter()
    .map(|c| (c.to_string(), json!("auto")))
    .collect();
    state
        .store
        .set_policy(&owner(), &hand.id, &json!({ "modes": modes }))
        .unwrap();
    let direct = todo(&state, "by hand");
    give(&state, &direct, "Hand", "by hand").unwrap();
    assert_eq!(
        stands(&state, &direct).0,
        "queued",
        "its rules let it start"
    );
    let id = todo(&state, "Send the report");
    let through = Give {
        via: Some("a program"),
        ..plain("Hand", "Send the report")
    };
    super::handoff::give(&state, &id, &through).unwrap();
    assert_eq!(stands(&state, &id).0, "needs_you");
    // even with the taint rule off
    let id = todo(&state, "Send it again");
    state
        .store
        .set_policy(
            &owner(),
            &hand.id,
            &json!({ "modes": modes, "taint_guard": false }),
        )
        .unwrap();
    super::handoff::give(&state, &id, &through).unwrap();
    assert_eq!(stands(&state, &id).0, "needs_you");
}

/// Work asked of agents that isn't a to-do has a row of its own; a to-do's
/// run never has a second one.
#[tokio::test]
async fn test_other_work_is_listed_once() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Tidy the notes");
    give(&state, &id, "Hand", "Tidy the notes").unwrap();
    assert_eq!(view(&state).unwrap()["other"], json!([]));
    state
        .store
        .create_agent_task(
            &owner(),
            Some("ask_1"),
            Some(&hand.id),
            "look",
            "look",
            &[],
            None,
            false,
        )
        .unwrap();
    let other = view(&state).unwrap()["other"].clone();
    assert_eq!(other.as_array().unwrap().len(), 1);
    assert_eq!(
        (&other[0]["from"], &other[0]["what"]),
        (&json!("ask"), &json!("look"))
    );
}

/// A CONNECTED APP is never started: the to-do waits until it looks, it sees
/// only the words it was given, and its word closes it.
#[tokio::test]
async fn test_a_connected_app_picks_its_to_dos_up_itself() {
    let (state, _tmp) = state();
    let app = |name: &str| {
        state
            .store
            .save_agent(
                &owner(),
                None,
                &hearthloom_core::store::AgentIn {
                    name: name.into(),
                    harness: "connection".into(),
                    config: json!({}),
                    enabled: Some(true),
                },
            )
            .unwrap()
    };
    let (chat, other) = (app("Chat"), app("Other app"));
    let id = todo(&state, "Private thought: ask for a refund");
    give(&state, &id, "Chat", "Draft a refund letter").unwrap();
    assert!(state.store.agent_tasks(10, true).unwrap().is_empty());
    assert_eq!(stands(&state, &id), ("waiting".into(), "agent".into()));
    assert_eq!(given_to(&state, &other.id).unwrap(), Vec::<Value>::new());
    let mine = given_to(&state, &chat.id).unwrap();
    assert_eq!(mine[0]["what"], "Draft a refund letter");
    assert!(!json!(mine).to_string().contains("Private thought"));

    assert!(report(&state, &other, &id, "done", "mine now").is_err());
    report(&state, &chat, &id, "start", "").unwrap();
    assert_eq!(stands(&state, &id).0, "picked_up");
    assert!(report(&state, &chat, &id, "done", "").is_err(), "says what");
    report(&state, &chat, &id, "done", "Here it is").unwrap();
    assert_eq!(status(&state, &id), "done");
    // what it said can still be read, with the vault open
    assert!(view(&state).unwrap()["finished"][0]["result"].is_null());
    state.store.vault_unlock(5);
    assert_eq!(view(&state).unwrap()["finished"][0]["result"], "Here it is");
    state.store.vault_lock();
    assert!(report(&state, &chat, &id, "done", "again").is_err());

    // the owner judges this one; and it can hand one back
    let id = todo(&state, "Another");
    let g = Give {
        decides: "me",
        ..plain("Chat", "Another")
    };
    super::handoff::give(&state, &id, &g).unwrap();
    report(&state, &chat, &id, "done", "ok").unwrap();
    assert_eq!(stands(&state, &id), ("check".into(), "me".into()));
    give(&state, &id, "Chat", "Once more").unwrap();
    report(&state, &chat, &id, "not_done", "no access").unwrap();
    assert_eq!(stands(&state, &id), ("not_done".into(), "me".into()));
    // each is among the owner's messages, by the words the app was given
    let told = super::agent_log::list(&state, &Default::default(), 10, 0).unwrap();
    let mut told: Vec<_> = told["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["label"].clone(), m["about"].clone(), m["text"].clone()))
        .collect();
    told.sort_by_key(|t| t.2.to_string());
    let line = |a: &str, b: &str, c: &str| (json!(a), json!(b), json!(c));
    assert_eq!(
        told,
        [
            line("Finished", "Draft a refund letter", "Here it is"),
            line("Didn't finish", "Once more", "no access"),
            line("Finished", "Another", "ok"),
        ]
    );
}
