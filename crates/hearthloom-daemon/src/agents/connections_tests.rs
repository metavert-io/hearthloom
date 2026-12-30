//! Connected apps (connections.rs), end to end through the daemon: an app
//! connected as an agent Hearthloom never runs, whose key reaches `/mcp`
//! alone, loses access at once when stopped or revoked, and is made only by
//! the owner with the vault open.

use axum::http::StatusCode;
use hearthloom_core::store::Clearance;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::order_tests::{owner, state};
use super::*;

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Value,
    secret: &str,
) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// An admin key — the owner's own hand — as (its id, its secret).
fn admin(state: &AppState) -> (String, String) {
    let (row, secret) = state
        .store
        .create_api_key_scoped(&owner(), "cli", &["admin".into()], None, None)
        .unwrap();
    (row.id, secret)
}

/// Open the vault for the viewer that key reads as.
fn unlock(state: &AppState, key_id: &str) {
    let _me = hearthloom_core::store::enter_viewer(&format!("key:{key_id}"));
    state.store.vault_unlock(5);
}

fn mcp_list() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
}

fn connect_body(name: &str, reach: &str) -> Value {
    json!({"name": name, "client": "claude", "role": "drafts my posts", "reach": reach,
           "ask": false, "may_propose": true})
}

/// A connection made through the route by the owner with the vault open:
/// (the answer, the admin secret).
async fn connected(state: &AppState, app: &axum::Router, name: &str) -> (Value, String) {
    let (id, admin) = admin(state);
    unlock(state, &id);
    let (status, body) = call(
        app,
        "POST",
        "/v1/agents/connections",
        connect_body(name, "everything_but_health"),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (body, admin)
}

/// A connection's agent, made in the store (no key).
fn connection_agent(state: &AppState, name: &str) -> AgentRow {
    let agent = state
        .store
        .save_agent(
            &owner(),
            None,
            &hearthloom_core::store::AgentIn {
                name: name.into(),
                harness: "connection".into(),
                config: json!({"client": "chatgpt"}),
                enabled: Some(true),
            },
        )
        .unwrap();
    publish_all(state);
    state
        .store
        .agent_clearance_set(&owner(), &agent.id, &Clearance::all())
        .unwrap();
    agent
}

/// HEARTHLOOM NEVER RUNS A CONNECTED APP: Ask never picks it (even with
/// "Ask may use" switched on) and refuses a hand-off naming it; dispatch
/// refuses it before any policy; no standing order can be made for it; its
/// bridge refuses to run; and the catalog keeps it out of every "add an
/// agent" suggestion.
#[tokio::test]
async fn test_a_connected_app_is_never_dispatched_delegated_or_ordered() {
    let (state, _tmp) = state();
    let agent = connection_agent(&state, "chat-helper");
    let_ask_use(&state, &agent.id);
    assert!(is_connected_app(&agent));
    assert!(ask_may_not_use(&state, &agent).is_some());

    // Ask names it: refused, saying why
    let card = propose(
        &state,
        None,
        false,
        "draft the newsletter",
        "brief",
        &["read".into()],
        Some("chat-helper"),
        None,
    )
    .unwrap();
    assert_eq!(card["task"]["status"], "refused", "{card}");
    assert!(
        card["task"]["error"]
            .as_str()
            .unwrap()
            .contains("connected app"),
        "{card}"
    );
    // Ask names no one: the only agent there is never chosen
    let card = propose(
        &state,
        None,
        false,
        "draft the newsletter",
        "brief",
        &["read".into()],
        None,
        None,
    )
    .unwrap();
    assert!(card["task"]["agent_id"].is_null(), "{card}");

    // a task that reached dispatch some other way is refused there
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            "sort my inbox",
            "sort my inbox",
            &["read".into()],
            None,
            false,
        )
        .unwrap();
    dispatch(&state, &owner(), &agent, &task, false).unwrap();
    let task = state.store.agent_task(&task.id).unwrap().unwrap();
    assert_eq!(task.status, "refused");

    // no standing order for it
    let body: orders::OrderBody = serde_json::from_value(json!({
        "agent": agent.id, "name": "daily-digest", "objective": "Summarise the day.",
        "report": "Three lines.", "schedule": {"kind": "daily", "at": "07:30", "tz": "UTC"},
    }))
    .unwrap();
    let err = orders::checked_input(&state, &body, None).unwrap_err();
    assert!(format!("{err:#}").contains("connected app"), "{err:#}");

    // its bridge runs nothing
    let h = harness_of(&agent).unwrap();
    assert!(h.connected_app && !h.envelope && !h.account_pool);
    let err = h
        .bridge
        .run(BridgeRun {
            state: &state,
            agent: &agent,
            task: &task,
            token: "t",
            seat: None,
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("never runs it"), "{err}");

    // never suggested as an agent to add, whatever the task
    for classes in [vec![], vec!["read".to_string()]] {
        let g = guidance(&classes, false);
        assert!(
            !g["fits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["id"] == "connection"),
            "{g}"
        );
    }
    // and its key is made only as a connection's
    assert!(mint_agent_key(&state, &agent, &owner()).is_err());
    // nor does it move to another node (its key stays here)
    assert!(movable(&state, &agent.id).is_err());
}

/// A CONNECTION'S KEY REACHES /mcp AND NOTHING ELSE: every other route the
/// router registers refuses it, run through the router.
#[tokio::test]
async fn test_a_connections_key_is_refused_on_every_route_but_mcp() {
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (made, _) = connected(&state, &app, "chat-helper").await;
    let secret = made["key"]["secret"].as_str().unwrap().to_string();
    let grants = state
        .store
        .api_key(made["key"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .grants
        .unwrap();
    assert!(grants.mcp_only);
    assert_eq!(grants.agent.as_deref(), made["connection"]["id"].as_str());
    assert!(grants.memory.can_write(), "may_propose was asked for");
    assert!(!grants.tasks.can_read() && !grants.notes.can_read() && !grants.capture);

    let (status, body) = call(&app, "POST", "/mcp", mcp_list(), &secret).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["tools"].is_array(), "{body}");

    let routes = crate::http::key_ceiling_tests::router_routes();
    assert!(routes.len() > 200);
    let mut checked = 0;
    for (method, template) in routes {
        if method == "POST" && template == "/mcp" {
            continue;
        }
        let uri: String = template
            .split('/')
            .map(|part| {
                if part.starts_with('{') {
                    "x".to_string()
                } else {
                    part.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let (status, body) = call(&app, &method, &uri, json!({}), &secret).await;
        // the harness callbacks never read an API key: they check their
        // own per-task or hook tokens, and refuse this one so
        let callback = uri.starts_with("/mcp/")
            || uri.starts_with("/v1/agents/hook/")
            || (uri.starts_with("/v1/agents/tasks/") && uri.ends_with("/report"));
        if callback && status.is_success() {
            assert_eq!(body["decision"], "deny", "{method} {uri}: {body}");
            checked += 1;
            continue;
        }
        assert!(
            !status.is_success(),
            "{method} {uri} answered {status} to a connection's key: {body}"
        );
        checked += 1;
    }
    assert!(checked > 200);
}

/// A STOPPED CONNECTION LOSES ACCESS AT ONCE, and comes back with a start;
/// a REVOKED one loses it for good (its key no longer verifies) and is
/// stopped too — its agent row stays.
#[tokio::test]
async fn test_a_stopped_or_revoked_connection_is_refused_on_mcp() {
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (made, admin) = connected(&state, &app, "chat-helper").await;
    let secret = made["key"]["secret"].as_str().unwrap().to_string();
    let id = made["connection"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::OK
    );

    let (status, body) = call(&app, "POST", "/v1/agents/stop", json!({"id": id}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = call(&app, "POST", "/v1/agents/start", json!({"id": id}), &admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::OK
    );

    // a scoped key can't revoke it; the owner can, with the vault locked
    let (status, _) = call(
        &app,
        "POST",
        &format!("/v1/agents/connections/{id}/revoke"),
        json!({}),
        &secret,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    state.store.vault_lock();
    let (status, body) = call(
        &app,
        "POST",
        &format!("/v1/agents/connections/{id}/revoke"),
        json!({}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["keys_revoked"], 1, "{body}");
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert!(state.store.agent_stopped(&id));
    assert!(state.store.agent(&id).unwrap().is_some(), "the row stays");
    let (_, listed) = call(&app, "GET", "/v1/agents/connections", json!({}), &admin).await;
    let row = &listed["connections"][0];
    assert_eq!(row["revoked"], true, "{listed}");
    assert_eq!(row["stopped"], true, "{listed}");
}

/// ONLY THE OWNER WITH THE VAULT OPEN CONNECTS AN APP: a scoped key and an
/// ordinary key are refused, and so is the owner with the vault locked.
#[tokio::test]
async fn test_connecting_an_app_needs_the_owner_and_an_open_vault() {
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (_, admin) = admin(&state);
    // the vault locked
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        connect_body("chat-helper", "all"),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // keys that aren't the owner's
    let (_, reader) = state
        .store
        .create_api_key_scoped(
            &owner(),
            "reader",
            &["read".into(), "mcp".into()],
            None,
            None,
        )
        .unwrap();
    let grants = hearthloom_core::store::KeyGrants {
        memory: hearthloom_core::store::Access::Read,
        ..Default::default()
    };
    let (_, scoped) = state
        .store
        .create_api_key_scoped(&owner(), "scoped", &[], None, Some(&grants))
        .unwrap();
    for key in [&reader, &scoped] {
        for (method, uri) in [
            ("POST", "/v1/agents/connections"),
            ("GET", "/v1/agents/connections"),
            ("GET", "/v1/agents/connections/chat-helper"),
            ("POST", "/v1/agents/connections/chat-helper/key"),
            ("POST", "/v1/agents/connections/chat-helper/revoke"),
        ] {
            let (status, body) =
                call(&app, method, uri, connect_body("chat-helper", "all"), key).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {body}");
        }
    }
    assert!(state.store.agents().unwrap().is_empty(), "nothing was made");
}

/// THE REACH PRESETS ARE EXISTING CLEARANCES: none, chosen compartments,
/// everything except health (work, personal, family), everything but the
/// vault — and read back as the same preset.
#[tokio::test]
async fn test_reach_presets_make_the_right_clearance() {
    use connections::{reach_clearance, reach_of};
    use hearthloom_core::store::MemoryLevel;
    let but_health = reach_clearance("everything_but_health", &[]).unwrap();
    assert_eq!(but_health.memory, MemoryLevel::Compartments);
    let mut held = but_health.compartments.clone();
    held.sort();
    assert_eq!(held, ["area:family", "area:personal", "area:work"]);
    assert!(!held.iter().any(|c| c.contains("health")));
    assert_eq!(reach_of(&but_health), "everything_but_health");
    assert_eq!(reach_clearance("all", &[]).unwrap(), Clearance::all());
    assert_eq!(reach_of(&Clearance::all()), "all");
    assert_eq!(
        reach_clearance("none", &[]).unwrap().memory,
        MemoryLevel::None
    );
    let chosen = reach_clearance("compartments", &["source:substack".into()]).unwrap();
    assert_eq!(chosen.compartments, ["source:substack"]);
    assert_eq!(reach_of(&chosen), "compartments");
    assert!(reach_clearance("compartments", &[]).is_err());
    assert!(reach_clearance("all", &["area:work".into()]).is_err());
    assert!(reach_clearance("everything", &[]).is_err());
    assert!(reach_clearance("compartments", &["area:secret".into()]).is_err());

    // through the route: the agent is stored with that clearance and charter
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (made, admin) = connected(&state, &app, "chat-helper").await;
    let id = made["connection"]["id"].as_str().unwrap();
    let stored = state.store.agent_clearance(id).unwrap();
    assert_eq!(reach_of(&stored), "everything_but_health");
    assert_eq!(
        state.store.agent_charter(id).unwrap().role,
        "drafts my posts"
    );
    assert!(!state.store.ask_may_use(id));
    assert_eq!(made["connection"]["reach"], "everything_but_health");
    assert_eq!(made["setup"]["auth"], "bearer");
    assert!(made["mcp_url"].as_str().unwrap().ends_with("/mcp"));

    // reach none: the connection is made, with no key and a note
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        connect_body("quiet-app", "none"),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["key"].is_null(), "{body}");
    assert!(body["note"].as_str().unwrap().contains("no key"), "{body}");
    // a name an agent already has is refused
    let (status, _) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        connect_body("Chat-Helper", "all"),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// THE KEY IS SHOWN ONCE: the list and one connection's view never carry
/// its secret; replacing it shows a new one once and the old one stops.
#[tokio::test]
async fn test_list_and_show_never_return_the_key() {
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (made, admin) = connected(&state, &app, "chat-helper").await;
    let secret = made["key"]["secret"].as_str().unwrap().to_string();
    let id = made["connection"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::OK
    );
    for uri in [
        "/v1/agents/connections".to_string(),
        format!("/v1/agents/connections/{id}"),
        "/v1/agents/connections/chat-helper".to_string(),
        "/v1/agents".to_string(),
        "/v1/agents/roster".to_string(),
    ] {
        let (status, body) = call(&app, "GET", &uri, json!({}), &admin).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        assert!(!body.to_string().contains(&secret), "{uri} showed the key");
    }
    let (_, shown) = call(
        &app,
        "GET",
        &format!("/v1/agents/connections/{id}"),
        json!({}),
        &admin,
    )
    .await;
    assert_eq!(shown["client"], "claude");
    assert!(shown["last_used_at"].is_string(), "{shown}");
    assert_eq!(shown["setup"]["client"], "claude");
    // the roster says it's a connected app
    let (_, roster) = call(&app, "GET", "/v1/agents/roster", json!({}), &admin).await;
    assert_eq!(roster["agents"][0]["connected_app"], true, "{roster}");

    // a new key: shown once, the old one stops at once
    let (status, body) = call(
        &app,
        "POST",
        &format!("/v1/agents/connections/{id}/key"),
        json!({}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let fresh = body["key"]["secret"].as_str().unwrap().to_string();
    assert_ne!(fresh, secret);
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &secret).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, "POST", "/mcp", mcp_list(), &fresh).await.0,
        StatusCode::OK
    );
    let (_, listed) = call(&app, "GET", "/v1/agents/connections", json!({}), &admin).await;
    assert!(!listed.to_string().contains(&fresh));
}

/// ASK FOR A CONNECTION: the key carries `ask` and its daily cap, and is
/// still /mcp only (its asks run restricted — `ask_restricted_tests.rs`;
/// over OAuth, `oauth_tests.rs`).
#[tokio::test]
async fn test_a_connection_with_ask_on() {
    let (state, _tmp) = state();
    let app = crate::http::router(state.clone());
    let (id, admin) = admin(&state);
    unlock(&state, &id);
    let (status, body) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        json!({"name": "chat-helper", "client": "claude_code", "reach": "all",
               "ask": true, "asks_per_day": 20, "may_propose": false}),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let grants = state
        .store
        .api_key(body["key"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .grants
        .unwrap();
    assert!(grants.ask && grants.mcp_only);
    assert_eq!(grants.asks_per_day, Some(20));
    assert!(!grants.memory.can_write());
    assert_eq!(body["connection"]["ask"], true);
    assert_eq!(body["setup"]["auth"], "bearer");
    let secret = body["key"]["secret"].as_str().unwrap();
    assert_eq!(
        call(&app, "POST", "/v1/query", json!({"question": "hi"}), secret)
            .await
            .0,
        StatusCode::FORBIDDEN,
        "Ask is reached through /mcp only"
    );
}

/// CHATGPT NEEDS OAUTH: on a node with no public https address it is
/// refused before anything is written (it couldn't reach the node, and it
/// can't send a key), and asking for a key for it is refused everywhere.
#[tokio::test]
async fn test_chatgpt_needs_oauth_and_leaves_nothing_behind() {
    let (state, _tmp) = state();
    crate::oauth::set_test_base(None);
    let app = crate::http::router(state.clone());
    let (id, admin) = admin(&state);
    unlock(&state, &id);
    for body in [
        json!({"name": "chat", "client": "chatgpt", "reach": "all"}),
        json!({"name": "chat", "client": "chatgpt", "reach": "all", "sign_in": "key"}),
        json!({"name": "chat", "client": "claude", "reach": "all", "sign_in": "oauth"}),
        json!({"name": "chat", "client": "claude_code", "reach": "all", "sign_in": "magic"}),
        json!({"name": "chat", "client": "claude_code", "reach": "all",
               "redirect_uri": "https://app.example/cb"}),
    ] {
        let (status, answer) =
            call(&app, "POST", "/v1/agents/connections", body.clone(), &admin).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} → {answer}");
    }
    let (_, answer) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        json!({"name": "chat", "client": "chatgpt", "reach": "all"}),
        &admin,
    )
    .await;
    assert!(
        answer["error"].as_str().unwrap().contains("public https"),
        "{answer}"
    );
    assert!(state.store.agents().unwrap().is_empty());
    assert!(state.store.oauth_clients().unwrap().is_empty());
    // Claude with no OAuth here: the key, as before
    let (status, made) = call(
        &app,
        "POST",
        "/v1/agents/connections",
        connect_body("helper", "all"),
        &admin,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["connection"]["sign_in"], "key");
    assert!(made["key"]["secret"].is_string());
    assert!(made["oauth"].is_null());
}

/// A CONNECTED APP IS NO ONE'S PICK: a recipe never goes to it — not by
/// the recipe's preference, the owner's pick or as the only agent there
/// is —, a chain refuses it as either agent, and a task card that finds
/// only connected apps doesn't send the owner to switch on "Ask may use"
/// for one.
#[tokio::test]
async fn test_a_connected_app_takes_no_recipe_chain_or_task_card_hint() {
    let (state, tmp) = state();
    let app = connection_agent(&state, "Desk hand");
    let task = state
        .store
        .create_agent_task(
            &owner(),
            None,
            None,
            "draft the newsletter",
            "draft the newsletter",
            &["read".into()],
            None,
            false,
        )
        .unwrap();
    let card = task_card(&state, &task).unwrap();
    assert!(card["guidance"]["ask_may_use"].is_null(), "{card}");

    let made = recipes::create(
        &state,
        "Open tasks",
        "---recipe\nsummary: Lists open tasks.\nneeds: read\nagent: Desk hand\n---\nList the open tasks.",
        false,
    )
    .unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let none = recipes::RunIn::default();
    assert!(
        recipes::draft(&state, &id, &none).is_err(),
        "the only agent there is"
    );
    let picked = recipes::RunIn {
        agent: Some(app.id.clone()),
        ..recipes::RunIn::default()
    };
    assert!(
        recipes::draft(&state, &id, &picked).is_err(),
        "the owner's pick"
    );
    let runner = super::order_tests::new_agent(
        &state,
        "Runner",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    let d = recipes::draft(&state, &id, &none).unwrap();
    assert_eq!(d["agent"]["id"], runner.id.as_str(), "{d}");

    let err = chain::propose(
        &state,
        &runner.id,
        "fetch the changelog",
        &app.id,
        "summarise it",
        &["read".into()],
    )
    .unwrap_err();
    assert!(err.to_string().contains("connected app"), "{err}");
}
