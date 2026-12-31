//! A to-do handed to an agent (v85, handoff.rs).

use serde_json::json;

use super::handoff::{ask_begins, ask_ended, give, view};
use super::order_tests::{new_agent, owner, state};
use super::*;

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
    assert_eq!(kept.brief, "Compare the two quotes. Be brief.");
    assert!(kept.tainted.is_none() && kept.ask_id.is_none());
    assert_ne!(kept.status, "refused");

    let now = view(&state).unwrap();
    assert_eq!(now["last"], json!(hand.id));
    assert_eq!(now["tasks"][&id]["agent"], "Hand");
    assert_eq!(now["tasks"][&id]["job"], job);
    let again = give(&state, &id, "Other", "again").unwrap_err();
    assert!(again.to_string().contains("already with Hand"), "{again}");

    // finished: the to-do still waits for the owner, and may be given again
    state
        .store
        .set_agent_task_status(&owner(), job, "done", Some("ok"), None, None)
        .unwrap();
    assert_eq!(view(&state).unwrap()["tasks"][&id]["state"], "done");
    assert_eq!(state.store.task(&id).unwrap().unwrap().status, "open");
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
    assert!(ask_begins(&state, &id, "Tidy the notes").is_err());
}

/// Ask's choice is remembered as Ask's, whatever came of it, and an ask that
/// answered instead of handing on leaves the to-do free to give again.
#[tokio::test]
async fn test_what_ask_chose_is_kept_on_the_to_do() {
    let (state, _tmp) = state();
    let hand = new_agent(&state, "Hand", json!({}));
    let id = todo(&state, "Compare the two quotes");
    ask_ended(&state, &id, Some("ask_1"), None, true);
    let now = view(&state).unwrap();
    assert_eq!(now["last"], "ask");
    assert_eq!(now["tasks"][&id]["state"], "answered");
    assert_eq!(now["tasks"][&id]["ask_id"], "ask_1");
    let card = give(&state, &id, "Hand", "Compare them").unwrap();
    ask_ended(
        &state,
        &id,
        Some("ask_2"),
        card["task"]["id"].as_str(),
        true,
    );
    let now = view(&state).unwrap();
    assert_eq!(now["last"], "ask");
    assert_eq!(now["tasks"][&id]["agent_id"], json!(hand.id));
}
