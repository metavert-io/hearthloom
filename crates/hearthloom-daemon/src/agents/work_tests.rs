//! One agent's tasks (work.rs): what the two routes answer, and what of it
//! shows while the vault is shut.

use axum::http::StatusCode;
use hearthloom_core::provider::Usage;
use hearthloom_core::store::Clearance;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::order_tests::{new_agent, owner, state};
use super::supervision_tests::{admin, file_summary, settled_message, unlock};
use super::*;

/// The owner at the page: a node's routes, and the key they are asked with.
struct Page {
    app: axum::Router,
    key_id: String,
    key: String,
}

fn page_of(state: &AppState) -> Page {
    let (key_id, key) = admin(state, "page");
    Page {
        app: crate::http::router(state.clone()),
        key_id,
        key,
    }
}

impl Page {
    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.get_as(uri, &self.key).await
    }

    async fn get_as(&self, uri: &str, key: &str) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn task(&self, id: &str) -> Value {
        let (status, card) = self.get(&format!("/v1/agents/tasks/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{card}");
        card
    }

    fn unlock(&self, state: &AppState) {
        unlock(state, &self.key_id);
    }
}

fn begins(state: &AppState, agent: &AgentRow, what: &str, sensitive: bool) -> String {
    let id = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            what,
            what,
            &[],
            None,
            sensitive,
        )
        .unwrap()
        .id;
    state
        .store
        .start_agent_task_run(&owner(), &id, "claude_code", None, None)
        .unwrap();
    id
}

fn rule(state: &AppState, term: &str) {
    state
        .store
        .add_privacy_rule(&owner(), "term", term)
        .unwrap();
}

/// WHAT A RUN SAID SHOWS WITH THE VAULT SHUT ONLY IF ITS REPORT MAY BE READ:
/// one a privacy rule put in the vault doesn't, and the card says so; one
/// kept there only from agents does.
#[tokio::test]
async fn test_a_result_is_closed_while_its_report_is_in_the_vault() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    rule(&state, "clinic");
    let plain = begins(&state, &scout, "count the boats", false);
    report(&state, &plain, true, "DONE. Twelve boats.").unwrap();
    let shut = begins(&state, &scout, "plan the week", false);
    report(&state, &shut, true, "DONE. The clinic is at nine.").unwrap();
    let broke = begins(&state, &scout, "plan the month", false);
    // what it was told, read, wrote and did can say what the report says
    rusqlite::Connection::open(state.home.db_path())
        .unwrap()
        .execute(
            "UPDATE agent_tasks SET brief = 'Ask the clinic.', outputs = '[{\"kind\":\"note\",\"id\":\"nt_1\"}]',
                    inputs = '[{\"what\":\"a web page (https://clinic.example)\"}]' WHERE id = ?1",
            [&broke],
        )
        .unwrap();
    let asks = |task: &str, status: &str| {
        let what = json!({"input": {"command": "curl clinic.example"}});
        let why = (status != "pending").then_some("human:test");
        state
            .store
            .add_approval(
                task,
                "tool",
                Some("web"),
                "curl clinic.example",
                &what,
                status,
                why,
            )
            .unwrap()
    };
    asks(&broke, "denied");
    let asked = asks(&plain, "pending");
    report(&state, &broke, false, "The clinic didn't answer.").unwrap();
    // its clearance changed while it ran: filed where no agent reads
    let kept = begins(&state, &scout, "count again", false);
    state
        .store
        .agent_clearance_set(&owner(), &scout.id, &Clearance::all())
        .unwrap();
    report(&state, &kept, true, "DONE. Thirteen.").unwrap();

    for id in [&shut, &broke] {
        let card = owners.task(id).await;
        assert!(!card.to_string().contains("clinic"), "{card}");
        assert_eq!(card["report_closed"], true);
        assert_eq!(card["report"], Value::Null);
        assert_eq!(card["task"]["outputs"], Value::Null);
    }
    assert_eq!(owners.task(&plain).await["approvals"][0]["id"], asked);
    for (id, says) in [(&plain, "DONE. Twelve boats."), (&kept, "DONE. Thirteen.")] {
        let card = owners.task(id).await;
        assert_eq!(card["task"]["result"], says);
        assert_eq!(card["report_closed"], false);
    }
    owners.unlock(&state);
    let card = owners.task(&shut).await;
    assert_eq!(card["task"]["result"], "DONE. The clinic is at nine.");
    assert_eq!(card["report_closed"], false);
    assert!(card["report"]["episode"].is_string());
    let card = owners.task(&broke).await;
    assert_eq!(card["task"]["brief"], "Ask the clinic.");
    assert_eq!(card["approvals"][0]["status"], "denied");
    assert_eq!(card["task"]["outputs"][0]["id"], "nt_1");
}

/// THE LINKS THAT LED TO AN EMPTY SEARCH: a report's leads to its task, a
/// settled thread's summary to that memory.
#[tokio::test]
async fn test_a_report_links_to_its_task_and_a_summary_to_its_memory() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    let run = begins(&state, &scout, "count the boats\nThen paint them", false);
    report(&state, &run, true, "DONE. Twelve boats.").unwrap();
    let summary = file_summary(&state, "thread:th_1", "How many boats");
    let at = hearthloom_core::time::now_utc();
    let settled = settled_message(&scout, 1, &at, &summary);
    state
        .store
        .messages_apply(&json!({ "items": [settled] }))
        .unwrap();

    let link = format!("#/agents/{}/tasks/{run}", scout.id);
    let (_, roster) = owners.get("/v1/agents/roster").await;
    let last = &roster["agents"][0]["last_report"];
    assert_eq!((&last["link"], &last["task"]), (&json!(link), &json!(run)));
    assert_eq!(last["line"], "count the boats");
    let (_, digest) = owners.get("/v1/agents/digest").await;
    let moved = digest["moved"].as_array().unwrap();
    let of = |kind: &str| moved.iter().find(|m| m["kind"] == kind).unwrap();
    assert_eq!(of("run")["link"], json!(link));
    assert_eq!(of("run")["agent_id"], json!(scout.id));
    assert_eq!(of("thread")["link"], json!(format!("#/episode/{summary}")));
}

fn lines(page: &Value, part: &str) -> Vec<String> {
    page[part]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let word = |k: &str| t[k].as_str().unwrap_or("-").to_string();
            format!("{} | {} | {}", word("line"), word("state"), word("says"))
        })
        .collect()
}

/// THE LIST: what it has now, then what it did, in words; a filter; a page
/// after another; and the counts, which are of every task and no page.
#[tokio::test]
async fn test_the_list_says_what_it_does_and_did() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    let other = new_agent(&state, "Marketing lead", json!({}));
    let long = format!(
        "**DONE** - Twelve boats:\n- two moored\u{202e}\n- ten out\n\n{}",
        "word ".repeat(100)
    );
    let counted = begins(&state, &scout, "Count the boats\nOne by one.", false);
    report(&state, &counted, true, &long).unwrap();
    let not = begins(&state, &scout, "Open the gate", false);
    report(&state, &not, true, "NOT DONE: it is locked.").unwrap();
    let broke = begins(&state, &scout, "Ring the bell", false);
    report(&state, &broke, false, "the rope broke").unwrap();
    let no = begins(&state, &scout, "Paint it", false);
    super::cancel(&state, &no, "human:test").unwrap();
    let going = begins(&state, &scout, "Sweep the deck", false);
    report(
        &state,
        &begins(&state, &other, "Write the news", false),
        true,
        "DONE",
    )
    .unwrap();

    let (status, page) = owners.get("/v1/agents/tasks?agent=scout").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        lines(&page, "open"),
        ["Sweep the deck | working | Running."]
    );
    assert_eq!(page["open"][0]["id"], json!(going));
    let mut ended = lines(&page, "tasks");
    ended.sort();
    assert_eq!(
        ended,
        [
            "Count the boats | finished | Finished.",
            "Open the gate | unfinished | Ended, but the agent says it isn't done.",
            "Paint it | stopped | Cancelled by you.",
            "Ring the bell | unfinished | Failed.",
        ]
    );
    assert_eq!(
        page["counts"],
        json!({"now": 1, "finished": 1, "unfinished": 3})
    );
    assert_eq!(page["next"], Value::Null);
    let row = |id: &str| {
        let tasks = page["tasks"].as_array().unwrap();
        tasks.iter().find(|t| t["id"] == id).unwrap().clone()
    };
    let text = row(&counted)["excerpt"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("Twelve boats:\n- two moored⟦U+202E⟧\n- ten out\n"),
        "{text}"
    );
    assert!(
        text.ends_with("word…") && text.chars().count() < 320,
        "{text}"
    );
    assert_eq!(row(&not)["excerpt"], "it is locked.");
    assert_eq!(row(&broke)["excerpt"], "the rope broke");
    assert_eq!(row(&no)["excerpt"], Value::Null, "said already");
    assert_eq!(
        (&row(&counted)["has_report"], &row(&no)["has_report"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(row(&counted)["agent"]["name"], "Scout");
    assert!(row(&counted)["seconds"].is_i64());

    let (_, now) = owners.get("/v1/agents/tasks?agent=scout&state=now").await;
    assert_eq!(
        (lines(&now, "open").len(), lines(&now, "tasks").len()),
        (1, 0)
    );
    let (_, well) = owners
        .get("/v1/agents/tasks?agent=scout&state=finished")
        .await;
    assert_eq!(
        (lines(&well, "open").len(), lines(&well, "tasks").len()),
        (0, 1)
    );
    let (mut seen, mut next) = (Vec::new(), String::new());
    loop {
        let (_, page) = owners
            .get(&format!("/v1/agents/tasks?limit=2&before={next}"))
            .await;
        assert_eq!(
            page["open"].as_array().unwrap().len(),
            usize::from(next.is_empty())
        );
        assert_eq!(page["counts"]["finished"], 2, "every agent's");
        seen.extend(lines(&page, "tasks"));
        match page["next"].as_str() {
            Some(mark) => next = mark.replace(',', "%2C"),
            None => break,
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 5);
    for odd in ["state=paid", "before=soon", "agent=nobody"] {
        let (status, _) = owners.get(&format!("/v1/agents/tasks?{odd}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{odd}");
    }
}

/// WITH THE VAULT SHUT nothing of it is on the list or in its counts, and
/// such a task's own page asks for the vault: one born of it, one whose to-do
/// was put there since, one whose request a rule matches. What a closed report
/// says shows nowhere either.
#[tokio::test]
async fn test_nothing_of_the_vault_is_listed_or_counted_while_it_is_shut() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    let ends = |what: &str, sensitive: bool, said: &str| {
        let id = begins(&state, &scout, what, sensitive);
        report(&state, &id, true, said).unwrap();
        id
    };
    let plain = ends("count the boats", false, "DONE. The clinic is shut.");
    let born = ends("count the rings", true, "DONE. Three.");
    let matched = ends("call the clinic", false, "DONE. Called.");
    let todo = state
        .store
        .add_task(
            &owner(),
            "plain",
            "count the coins",
            None,
            None,
            "one-time",
            "personal",
            None,
            None,
            &[],
        )
        .unwrap();
    let before = ends("count the coins", false, "NOT DONE. The box is shut.");
    let put_away = ends("count the coins", false, "DONE. Nine.");
    let given = json!({"to": scout.id, "job": put_away, "earlier": [before]});
    state
        .store
        .set_task_handoff(&owner(), &todo, &given)
        .unwrap();
    let list = "/v1/agents/tasks?agent=scout";
    let (_, page) = owners.get(list).await;
    let tasks = page["tasks"].as_array().unwrap();
    let row = tasks.iter().find(|t| t["id"] == put_away).unwrap();
    assert_eq!(
        row["from"],
        json!({"kind": "you", "name": null, "todo": todo})
    );
    rule(&state, "clinic");
    rusqlite::Connection::open(state.home.db_path())
        .unwrap()
        .execute("UPDATE tasks SET scope = 'private' WHERE id = ?1", [&todo])
        .unwrap();

    let (_, page) = owners.get(list).await;
    assert_eq!(page["tasks"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["tasks"][0]["id"], json!(plain));
    assert_eq!(page["tasks"][0]["excerpt"], Value::Null);
    assert_eq!(page["tasks"][0]["report_closed"], true);
    assert_eq!(
        page["counts"],
        json!({"now": 0, "finished": 1, "unfinished": 0})
    );
    assert!(!page.to_string().contains("clinic"), "{page}");
    for id in [&born, &matched, &put_away, &before] {
        let (status, body) = owners.get(&format!("/v1/agents/tasks/{id}")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    owners.unlock(&state);
    let (_, page) = owners.get(list).await;
    assert_eq!(
        page["counts"],
        json!({"now": 0, "finished": 4, "unfinished": 1})
    );
    let (_, card) = owners.get(&format!("/v1/agents/tasks/{put_away}")).await;
    assert_eq!(card["todo"], json!({"id": todo, "line": "count the coins"}));
}

/// ONE TASK: its words, times and cost. A cost nobody recorded is said to be
/// unknown, one of a subscription to be an estimate, and none with the vault
/// shut.
#[tokio::test]
async fn test_one_task_says_what_it_cost_and_never_nothing() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    let run = begins(&state, &scout, "Count the boats\nOne by one.", false);
    report(&state, &run, true, "DONE. Twelve\u{200b} boats.").unwrap();
    let shut = owners.task(&run).await;
    assert_eq!(shut["cost"], Value::Null);
    assert_eq!(shut["line"], "Count the boats");
    assert_eq!(shut["task"]["request"], "Count the boats\nOne by one.");
    assert_eq!(shut["task"]["result"], "DONE. Twelve⟦U+200B⟧ boats.");
    assert_eq!(
        (&shut["state"], &shut["says"], &shut["from"]["kind"]),
        (&json!("finished"), &json!("Finished."), &json!("you"))
    );
    assert!(shut["times"]["started"].is_string() && shut["times"]["seconds"].is_i64());
    assert_eq!(
        (&shut["next"], &shut["note_sent"]),
        (&json!([]), &json!(false))
    );
    owners.unlock(&state);
    assert_eq!(
        owners.task(&run).await["cost"],
        json!({"usd": null, "estimated": false, "models": [], "unknown": true})
    );
    let usage = Usage {
        input_tokens: 1_000_000,
        ..Default::default()
    };
    for model in ["subscription:claude-opus-4-5", "a-model-with-no-price"] {
        state
            .store
            .record_llm_usage(
                "n",
                "agent",
                Some(&run),
                "x",
                model,
                "high",
                &usage,
                1,
                "ok",
            )
            .unwrap();
    }
    let cost = owners.task(&run).await["cost"].clone();
    assert!(cost["usd"].as_f64().unwrap() > 0.0, "{cost}");
    assert_eq!(
        (&cost["estimated"], &cost["unknown"], &cost["models"]),
        (
            &json!(true),
            &json!(true),
            &json!(["claude-opus-4-5", "a-model-with-no-price"])
        )
    );
}

/// The owner only: an agent's own key reads neither its list nor a task.
#[tokio::test]
async fn test_an_agents_key_reads_neither_route() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    state
        .store
        .agent_clearance_set(&owner(), &scout.id, &Clearance::all())
        .unwrap();
    let key = mint_agent_key(&state, &scout, &owner()).unwrap();
    let run = begins(&state, &scout, "count the boats", false);
    for uri in [
        "/v1/agents/tasks".to_string(),
        "/v1/agents/tasks?agent=scout".into(),
        format!("/v1/agents/tasks/{run}"),
    ] {
        let (status, _) = owners.get_as(&uri, &key).await;
        assert!(
            [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN].contains(&status),
            "{uri}: {status}"
        );
    }
}

/// WHAT KEEPS A TASK, IN A SENTENCE: the runner's own notes never show as
/// they are, and no sentence has a "job" in it.
#[tokio::test]
async fn test_what_a_task_waits_for_is_a_plain_sentence() {
    let (state, _tmp) = state();
    let owners = page_of(&state);
    let scout = new_agent(&state, "Scout", json!({}));
    let run = begins(&state, &scout, "write to them", false);
    for (status, error, says) in [
        (
            "queued",
            "waiting: for Scout's fetch task to finish",
            "Not started: it waits for another task to bring back what it needs.",
        ),
        (
            "queued",
            "waiting: for nodes to upgrade — laptop is at 0.5.1",
            "Not started: another of your computers needs a newer Hearthloom first.",
        ),
        (
            "queued",
            "waiting: Scout has used its monthly budget",
            "Not started: Scout has used its monthly budget.",
        ),
        (
            "refused",
            "your agent settings don't allow \"spend\" actions",
            "It never ran: your agent settings don't allow \"spend\" actions.",
        ),
    ] {
        state
            .store
            .set_agent_task_status(&owner(), &run, status, None, Some(error), None)
            .unwrap();
        let card = owners.task(&run).await;
        assert_eq!(card["says"], says);
        assert_eq!(card["report_closed"], false, "Hearthloom's own words");
    }
    let (_, page) = owners.get("/v1/agents/tasks").await;
    assert_eq!(page["tasks"][0]["state"], "declined");
    assert_eq!(page["tasks"][0]["excerpt"], Value::Null, "said already");
}
