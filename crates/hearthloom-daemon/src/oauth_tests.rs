//! The node's OAuth server, through the whole router and its middleware.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use hearthloom_core::store::{Access, AgentIn, AgentRow, Clearance, KeyGrants};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

const BASE: &str = "https://node.example";
const CHATGPT: &str = "https://chatgpt.com/connector_platform_oauth_redirect";
const CLAUDE: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters-0123456789";

fn owner() -> Actor {
    Actor::new("human:owner")
}

/// A node with a login (the owner signed in once: their session cookie)
/// and OAuth on at `BASE`.
fn node() -> (AppState, tempfile::TempDir, String) {
    set_test_base(Some(BASE));
    let tmp = tempfile::tempdir().unwrap();
    let home = hearthloom_core::paths::Home::at(tmp.path());
    home.init().unwrap();
    let state = AppState {
        store: std::sync::Arc::new(hearthloom_core::store::Store::open(&home.db_path()).unwrap()),
        home,
        embedder: None,
        llm: None,
        auth_locked: Default::default(),
        bus: Default::default(),
        killswitch: Default::default(),
        running: Default::default(),
    };
    state
        .store
        .create_admin(&owner(), "owner@example.com", "a long enough password")
        .unwrap();
    state
        .auth_locked
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let session = state
        .store
        .login("owner@example.com", "a long enough password")
        .unwrap()
        .unwrap();
    (state, tmp, session)
}

/// A connection: an agent cleared for all of the record, with its key.
fn connection(state: &AppState) -> (AgentRow, String, String) {
    let agent = state
        .store
        .save_agent(
            &owner(),
            None,
            &AgentIn {
                name: "Pocket assistant".into(),
                harness: "claude_code".into(),
                config: json!({}),
                enabled: Some(true),
            },
        )
        .unwrap();
    let clearance = Clearance::check(&json!({"memory": "all"})).unwrap();
    crate::agents::clearance::set_clearance(state, &agent.id, &clearance, &owner()).unwrap();
    let grants = KeyGrants {
        memory: Access::Read,
        agent: Some(agent.id.clone()),
        ..Default::default()
    };
    let (row, secret) = state
        .store
        .create_api_key_scoped(
            &owner(),
            &format!("agent:{}", agent.name),
            &[],
            None,
            Some(&grants),
        )
        .unwrap();
    state
        .store
        .set_agent_credentials(&agent.id, Some(&row.id), None)
        .unwrap();
    (agent, row.id, secret)
}

fn client(state: &AppState, key_id: &str, kind: &str, redirect: Option<&str>) -> (String, String) {
    let (row, secret) = state
        .store
        .oauth_client_create(&owner(), key_id, kind, redirect, None)
        .unwrap();
    (row.client_id, secret)
}

fn challenge() -> String {
    base64url(&Sha256::digest(VERIFIER.as_bytes()))
}

async fn send(state: &AppState, request: Request<Body>) -> axum::response::Response {
    crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap()
}

async fn text(response: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    String::from_utf8_lossy(&bytes).to_string()
}

async fn body_json(response: axum::response::Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap_or(Value::Null)
}

fn encode(pairs: &[(&str, &str)]) -> String {
    serde_urlencoded::to_string(pairs).unwrap()
}

fn get(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", "node.example");
    if let Some(s) = session {
        request = request.header("cookie", format!("hl_session={s}"));
    }
    request.body(Body::empty()).unwrap()
}

fn authorize_query(client_id: &str, redirect: &str, extra: &[(&str, &str)]) -> String {
    let challenge = challenge();
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "st-123"),
        ("scope", "mcp offline_access"),
        ("resource", "https://node.example/mcp"),
    ];
    for (k, v) in extra {
        pairs.retain(|(name, _)| name != k);
        if !v.is_empty() {
            pairs.push((k, v));
        }
    }
    encode(&pairs)
}

/// The hidden fields of a consent page, as its form would post them.
fn form_fields(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in html.split("<input type=\"hidden\" name=\"").skip(1) {
        let (name, rest) = part.split_once("\" value=\"").unwrap();
        let value = rest.split_once('"').unwrap().0;
        let value = value
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        out.push((name.to_string(), value));
    }
    out
}

fn decision_post(
    session: Option<&str>,
    fields: &[(String, String)],
    decision: &str,
    site: Option<&str>,
) -> Request<Body> {
    let mut pairs: Vec<(&str, &str)> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    pairs.push(("decision", decision));
    let mut request = Request::builder()
        .method("POST")
        .uri("/oauth/authorize")
        .header("host", "node.example")
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some(site) = site {
        request = request.header("sec-fetch-site", site);
    }
    if let Some(s) = session {
        request = request.header("cookie", format!("hl_session={s}"));
    }
    request.body(Body::from(encode(&pairs))).unwrap()
}

fn location(response: &axum::response::Response) -> String {
    response
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

fn query_of(uri: &str) -> std::collections::HashMap<String, String> {
    let url = reqwest::Url::parse(uri).unwrap();
    url.query_pairs()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// The consent page for this request, then Approve: the code.
async fn approve(
    state: &AppState,
    session: &str,
    client_id: &str,
    redirect: &str,
    extra: &[(&str, &str)],
) -> String {
    let page = send(
        state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query(client_id, redirect, extra)
            ),
            Some(session),
        ),
    )
    .await;
    assert_eq!(page.status(), StatusCode::OK);
    let fields = form_fields(&text(page).await);
    let back = send(
        state,
        decision_post(Some(session), &fields, "approve", Some("same-origin")),
    )
    .await;
    assert_eq!(back.status(), StatusCode::SEE_OTHER);
    let to = location(&back);
    assert!(to.starts_with(redirect), "{to}");
    let q = query_of(&to);
    assert_eq!(q["state"], "st-123");
    assert_eq!(q["iss"], BASE);
    q["code"].clone()
}

fn token_post(pairs: &[(&str, &str)], basic: Option<(&str, &str)>) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/oauth/token")
        .header("host", "node.example")
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some((id, secret)) = basic {
        use base64::Engine;
        let raw = format!("{id}:{secret}");
        request = request.header(
            "authorization",
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(raw)
            ),
        );
    }
    request.body(Body::from(encode(pairs))).unwrap()
}

async fn exchange(
    state: &AppState,
    client: (&str, &str),
    code: &str,
    redirect: &str,
    verifier: &str,
) -> axum::response::Response {
    send(
        state,
        token_post(
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect),
                ("code_verifier", verifier),
                ("resource", "https://node.example/mcp"),
            ],
            Some(client),
        ),
    )
    .await
}

fn mcp(token: Option<&str>) -> Request<Body> {
    mcp_rpc(token, "tools/list", json!({}))
}

fn mcp_rpc(token: Option<&str>, method: &str, params: Value) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "node.example")
        .header("content-type", "application/json");
    if let Some(t) = token {
        request = request.header("authorization", format!("Bearer {t}"));
    }
    request
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        ))
        .unwrap()
}

/// A full sign-in for a ChatGPT client: its id, secret, tokens and key.
async fn signed_in(state: &AppState, session: &str) -> (String, String, Value, String) {
    let (_, key_id, _) = connection(state);
    let (id, secret) = client(state, &key_id, "chatgpt", None);
    let code = approve(state, session, &id, CHATGPT, &[]).await;
    let response = exchange(state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::OK);
    (id, secret, body_json(response).await, key_id)
}

#[tokio::test]
async fn test_metadata_documents() {
    let (state, _tmp, _) = node();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let response = send(&state, get(path, None)).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let doc = body_json(response).await;
        assert_eq!(doc["resource"], "https://node.example/mcp");
        assert_eq!(doc["authorization_servers"], json!([BASE]));
    }
    let doc =
        body_json(send(&state, get("/.well-known/oauth-authorization-server", None)).await).await;
    assert_eq!(doc["issuer"], BASE);
    assert_eq!(
        doc["authorization_endpoint"],
        "https://node.example/oauth/authorize"
    );
    assert_eq!(doc["token_endpoint"], "https://node.example/oauth/token");
    assert_eq!(
        doc["revocation_endpoint"],
        "https://node.example/oauth/revoke"
    );
    assert_eq!(doc["response_types_supported"], json!(["code"]));
    assert_eq!(
        doc["grant_types_supported"],
        json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(doc["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        doc["token_endpoint_auth_methods_supported"],
        json!(["client_secret_basic", "client_secret_post"])
    );
    assert_eq!(doc["scopes_supported"], json!(["mcp", "offline_access"]));
    assert_eq!(doc["authorization_response_iss_parameter_supported"], true);
    assert!(doc.get("registration_endpoint").is_none());
}

#[tokio::test]
async fn test_oauth_is_off_without_an_https_base() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, _) = client(&state, &key_id, "chatgpt", None);
    let grant = hearthloom_core::store::OAuthGrant {
        client_id: id.clone(),
        key_id: key_id.clone(),
        scope: "mcp".into(),
        resource: None,
    };
    let tokens = state.store.oauth_issue(&grant, None).unwrap();
    for base in [None, Some("http://node.example")] {
        set_test_base(base.and_then(base_of).as_deref());
        let authorize = format!("/oauth/authorize?{}", authorize_query(&id, CHATGPT, &[]));
        for path in [
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/mcp",
            "/.well-known/oauth-authorization-server",
            authorize.as_str(),
        ] {
            assert_eq!(
                send(&state, get(path, Some(&session))).await.status(),
                StatusCode::NOT_FOUND,
                "{base:?} {path}"
            );
        }
        assert_eq!(
            send(&state, token_post(&[("grant_type", "refresh_token")], None))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        // the token stops working, and /mcp says nothing about OAuth
        let refused = send(&state, mcp(Some(&tokens.access_token))).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
        assert!(refused.headers().get("www-authenticate").is_none());
        let keyless = send(&state, mcp(None)).await;
        assert_eq!(keyless.status(), StatusCode::UNAUTHORIZED);
        assert!(keyless.headers().get("www-authenticate").is_none());
    }
    assert_eq!(
        base_of("https://Node.Example:8443/x/"),
        Some("https://node.example:8443".into())
    );
    assert_eq!(base_of("https://node.example/"), Some(BASE.into()));
}

#[tokio::test]
async fn test_a_full_sign_in_reaches_only_mcp() {
    let (state, _tmp, session) = node();
    let (_, _, tokens, _) = signed_in(&state, &session).await;
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);
    assert_eq!(tokens["scope"], "mcp offline_access");
    let access = tokens["access_token"].as_str().unwrap();
    let response = send(&state, mcp(Some(access))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let listed = body_json(response).await;
    assert!(listed["result"]["tools"].as_array().is_some(), "{listed}");
    for uri in [
        "/v1/search?q=x",
        "/v1/stats",
        "/v1/oauth/clients",
        "/health",
    ] {
        let mut request = get(uri, None);
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {access}").parse().unwrap());
        assert_eq!(
            send(&state, request).await.status(),
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }
    // a refresh token is never a bearer token
    let refresh = tokens["refresh_token"].as_str().unwrap();
    assert_eq!(
        send(&state, mcp(Some(refresh))).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn test_codes_need_pkce_and_are_spent_once() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "chatgpt", None);
    // the wrong verifier: refused, and the code is spent
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let wrong = "another-verifier-of-at-least-forty-three-characters-xyz";
    let response = exchange(&state, (&id, &secret), &code, CHATGPT, wrong).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "invalid_grant");
    let again = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(again.status(), StatusCode::BAD_REQUEST);
    // single use: the second exchange fails and takes the first's tokens
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let first = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(first.status(), StatusCode::OK);
    let access = body_json(first).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let second = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(second.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // no PKCE at the sign-in: back to the client with an error, no code
    let no_pkce = send(
        &state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query(&id, CHATGPT, &[("code_challenge", "")])
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(no_pkce.status(), StatusCode::SEE_OTHER);
    let q = query_of(&location(&no_pkce));
    assert_eq!(q["error"], "invalid_request");
    assert_eq!(q["iss"], BASE);
    assert!(!q.contains_key("code"));
    let plain = send(
        &state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query(&id, CHATGPT, &[("code_challenge_method", "plain")])
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(query_of(&location(&plain))["error"], "invalid_request");
}

#[tokio::test]
async fn test_a_code_is_only_for_its_client_and_redirect() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "chatgpt", None);
    let (other, other_secret) = client(&state, &key_id, "chatgpt", None);
    let per_connector = "https://chatgpt.com/connector/oauth/abc123";
    let code = approve(&state, &session, &id, per_connector, &[]).await;
    let response = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let response = exchange(&state, (&other, &other_secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // a code that reached another client is spent for its own, too
    let response = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // the wrong secret is the wrong client
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let response = exchange(&state, (&id, "hlcs_wrong"), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(response).await["error"], "invalid_client");
    // client_secret_post works as well
    let response = send(
        &state,
        token_post(
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", CHATGPT),
                ("code_verifier", VERIFIER),
                ("client_id", &id),
                ("client_secret", &secret),
            ],
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_resource_must_be_this_nodes_mcp() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "claude", None);
    let response = send(
        &state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query(&id, CLAUDE, &[("resource", "https://other.example/mcp")])
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(query_of(&location(&response))["error"], "invalid_target");
    let code = approve(&state, &session, &id, CLAUDE, &[]).await;
    let response = send(
        &state,
        token_post(
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", CLAUDE),
                ("code_verifier", VERIFIER),
                ("resource", "https://other.example/mcp"),
            ],
            Some((&id, &secret)),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "invalid_target");
}

#[tokio::test]
async fn test_redirects_per_kind_and_never_to_a_bad_one() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (chatgpt, _) = client(&state, &key_id, "chatgpt", None);
    let (claude, _) = client(&state, &key_id, "claude", None);
    let (local, _) = client(&state, &key_id, "local", None);
    let (other, _) = client(&state, &key_id, "other", Some("https://app.example/cb"));
    let cases: &[(&str, &str, bool)] = &[
        (&chatgpt, CHATGPT, true),
        (&chatgpt, "https://chatgpt.com/connector/oauth/x_y-z", true),
        (&chatgpt, "https://chatgpt.com.evil.example/", false),
        (
            &chatgpt,
            "https://chatgpt.com.evil.example/connector_platform_oauth_redirect",
            false,
        ),
        (&chatgpt, CLAUDE, false),
        (&claude, CLAUDE, true),
        (&claude, "https://claude.com/api/mcp/auth_callback", true),
        (&claude, "https://claude.ai/api/mcp/auth_callback/x", false),
        (&local, "http://localhost:8080/callback", true),
        (&local, "http://127.0.0.1:43999/cb", true),
        (&local, "http://localhost.evil.example/", false),
        (&local, "http://localhost.evil.example:8080/callback", false),
        (&other, "https://app.example/cb", true),
        (&other, "https://app.example/cb/", false),
        (&other, "https://evil.example/cb", false),
    ];
    for (id, redirect, ok) in cases {
        let response = send(
            &state,
            get(
                &format!("/oauth/authorize?{}", authorize_query(id, redirect, &[])),
                Some(&session),
            ),
        )
        .await;
        if *ok {
            assert_eq!(response.status(), StatusCode::OK, "{redirect}");
        } else {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{redirect}");
            assert!(response.headers().get("location").is_none(), "{redirect}");
        }
    }
    // an unknown client: a page, never a redirect
    let response = send(
        &state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query("hlc_nobody", CHATGPT, &[])
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get("location").is_none());
    // the consent page shows who and where, and can't be framed or run script
    let response = send(
        &state,
        get(
            &format!(
                "/oauth/authorize?{}",
                authorize_query(&chatgpt, CHATGPT, &[])
            ),
            Some(&session),
        ),
    )
    .await;
    let csp = response.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("frame-ancestors 'none'") && !csp.contains("script-src"));
    assert!(
        csp.contains("form-action 'self' https://chatgpt.com"),
        "{csp}"
    );
    let html = text(response).await;
    assert!(html.contains("ChatGPT") && html.contains("Pocket assistant"));
    assert!(
        html.contains("chatgpt.com") && html.contains("Everything in your record except the vault")
    );
    assert!(!html.contains("<script"));
}

#[tokio::test]
async fn test_refresh_rotates_and_reuse_revokes_the_family() {
    let (state, _tmp, session) = node();
    let (id, secret, tokens, _) = signed_in(&state, &session).await;
    let old = tokens["refresh_token"].as_str().unwrap().to_string();
    let refresh = |token: String| {
        let state = state.clone();
        let (id, secret) = (id.clone(), secret.clone());
        async move {
            send(
                &state,
                token_post(
                    &[("grant_type", "refresh_token"), ("refresh_token", &token)],
                    Some((&id, &secret)),
                ),
            )
            .await
        }
    };
    let response = refresh(old.clone()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let fresh = body_json(response).await;
    let new_access = fresh["access_token"].as_str().unwrap().to_string();
    assert_ne!(fresh["refresh_token"], tokens["refresh_token"]);
    assert_eq!(
        send(&state, mcp(Some(&new_access))).await.status(),
        StatusCode::OK
    );
    // the old refresh token again: refused, and the whole family goes
    let response = refresh(old).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "invalid_grant");
    assert_eq!(
        send(&state, mcp(Some(&new_access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let response = refresh(fresh["refresh_token"].as_str().unwrap().to_string()).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_revoking_the_client_the_key_or_stopping_the_agent_cuts_tokens() {
    let (state, _tmp, session) = node();
    let admin = state
        .store
        .create_api_key(&owner(), "cli", &["admin".into()], None)
        .unwrap();
    // the client, through the owner's route
    let (id, _, tokens, _) = signed_in(&state, &session).await;
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let request = Request::builder()
        .method("POST")
        .uri(format!("/v1/oauth/clients/{id}/revoke"))
        .header("authorization", format!("Bearer {}", admin.1))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&state, request).await.status(), StatusCode::OK);
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // the key
    let (_, _, tokens, key_id) = signed_in(&state, &session).await;
    let access = tokens["access_token"].as_str().unwrap().to_string();
    state.store.revoke_api_key(&owner(), &key_id).unwrap();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // stopping the agent: refused while stopped, back once started
    let (agent, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "local", None);
    let local = "http://localhost:8080/callback";
    let code = approve(&state, &session, &id, local, &[]).await;
    let response = exchange(&state, (&id, &secret), &code, local, VERIFIER).await;
    let access = body_json(response).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::OK
    );
    state
        .store
        .agent_stop_set(&owner(), &agent.id, true, "test")
        .unwrap();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::FORBIDDEN
    );
    state
        .store
        .agent_stop_set(&owner(), &agent.id, false, "")
        .unwrap();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::OK
    );
    // RFC 7009 revocation by the client itself
    let response = send(
        &state,
        Request::builder()
            .method("POST")
            .uri("/oauth/revoke")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(encode(&[
                ("token", access.as_str()),
                ("client_id", id.as_str()),
                ("client_secret", secret.as_str()),
            ])))
            .unwrap(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn test_the_decision_needs_this_page_and_this_session() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, _) = client(&state, &key_id, "chatgpt", None);
    let page = send(
        &state,
        get(
            &format!("/oauth/authorize?{}", authorize_query(&id, CHATGPT, &[])),
            Some(&session),
        ),
    )
    .await;
    let fields = form_fields(&text(page).await);
    // from another site, with everything else right
    for site in ["cross-site", "same-site"] {
        let response = send(
            &state,
            decision_post(Some(&session), &fields, "approve", Some(site)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{site}");
        assert!(response.headers().get("location").is_none());
    }
    // no Sec-Fetch-Site and no Origin
    let response = send(
        &state,
        decision_post(Some(&session), &fields, "approve", None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // without the consent token, or with the request altered
    let without: Vec<_> = fields
        .iter()
        .filter(|(k, _)| k != "consent")
        .cloned()
        .collect();
    let response = send(
        &state,
        decision_post(Some(&session), &without, "approve", Some("same-origin")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let changed: Vec<_> = fields
        .iter()
        .map(|(k, v)| {
            if k == "state" {
                (k.clone(), "another-state".to_string())
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect();
    let response = send(
        &state,
        decision_post(Some(&session), &changed, "approve", Some("same-origin")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // another session's page
    let other = state
        .store
        .login("owner@example.com", "a long enough password")
        .unwrap()
        .unwrap();
    let response = send(
        &state,
        decision_post(Some(&other), &fields, "approve", Some("same-origin")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // signed out
    let response = send(
        &state,
        decision_post(None, &fields, "approve", Some("same-origin")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // a cross-site navigation RENDERS the page (the browser rule lets it)
    let mut request = get(
        &format!("/oauth/authorize?{}", authorize_query(&id, CHATGPT, &[])),
        Some(&session),
    );
    request
        .headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert_eq!(send(&state, request).await.status(), StatusCode::OK);
    // Deny: back with access_denied, state and iss
    let response = send(
        &state,
        decision_post(Some(&session), &fields, "deny", Some("same-origin")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let q = query_of(&location(&response));
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], "st-123");
    assert_eq!(q["iss"], BASE);
    // an Origin of this node passes where Sec-Fetch-Site is missing
    let mut request = decision_post(Some(&session), &fields, "approve", None);
    request
        .headers_mut()
        .insert("origin", BASE.parse().unwrap());
    assert_eq!(send(&state, request).await.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn test_signed_out_goes_to_sign_in_and_back() {
    let (state, _tmp, _) = node();
    let (_, key_id, _) = connection(&state);
    let (id, _) = client(&state, &key_id, "chatgpt", None);
    let query = authorize_query(&id, CHATGPT, &[]);
    let response = send(&state, get(&format!("/oauth/authorize?{query}"), None)).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let to = location(&response);
    let next = to.strip_prefix("/?next=").unwrap();
    let pairs: Vec<(String, String)> = serde_urlencoded::from_str(&format!("next={next}")).unwrap();
    assert_eq!(pairs[0].1, format!("/oauth/authorize?{query}"));
    // a bad session cookie is signed out too
    let response = send(
        &state,
        get(&format!("/oauth/authorize?{query}"), Some("not-a-session")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    // a node with no login can't tell its owner: refused
    state
        .auth_locked
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let response = send(&state, get(&format!("/oauth/authorize?{query}"), None)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_mcp_without_a_token_says_where_to_sign_in() {
    let (state, _tmp, _) = node();
    let keyless = send(&state, mcp(None)).await;
    assert_eq!(keyless.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        keyless.headers()["www-authenticate"],
        "Bearer resource_metadata=\"https://node.example/.well-known/oauth-protected-resource/mcp\""
    );
    let bad = send(&state, mcp(Some("hloa_not-a-token"))).await;
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
    assert!(bad.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .starts_with("Bearer error=\"invalid_token\", resource_metadata="));
    // other paths keep today's answer
    let elsewhere = send(&state, get("/v1/stats", None)).await;
    assert_eq!(elsewhere.status(), StatusCode::UNAUTHORIZED);
    assert!(elsewhere.headers().get("www-authenticate").is_none());
}

#[tokio::test]
async fn test_only_the_owner_manages_clients() {
    let (state, _tmp, _) = node();
    let (_, key_id, connection_key) = connection(&state);
    let (admin_row, admin) = state
        .store
        .create_api_key(&owner(), "cli", &["admin".into()], None)
        .unwrap();
    let (ember_row, ember) = state
        .store
        .create_api_key(
            &owner(),
            "plugin:clipper",
            &["read".into(), "ingest".into(), "notify".into()],
            None,
        )
        .unwrap();
    state
        .store
        .install_plugin(
            &owner(),
            "clipper",
            "1.0.0",
            &json!({"name": "clipper"}),
            &["read".into(), "ingest".into(), "notify".into()],
            &ember_row.id,
            "local-only",
        )
        .unwrap();
    let ordinary = state
        .store
        .create_api_key(&owner(), "helper", &["read".into(), "mcp".into()], None)
        .unwrap()
        .1;
    let call = |method: &str, uri: &str, secret: &str, body: Value| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let create = json!({"key_id": key_id, "kind": "chatgpt"});
    for (who, secret) in [
        ("an ember", &ember),
        ("an ordinary key", &ordinary),
        ("the connection's own key", &connection_key),
    ] {
        for (method, uri) in [
            ("GET", "/v1/oauth/clients"),
            ("POST", "/v1/oauth/clients"),
            ("POST", "/v1/oauth/clients/hlc_x/revoke"),
        ] {
            assert_eq!(
                send(&state, call(method, uri, secret, create.clone()))
                    .await
                    .status(),
                StatusCode::FORBIDDEN,
                "{who}: {method} {uri}"
            );
        }
    }
    // the owner: making one needs the vault open
    assert_eq!(
        send(
            &state,
            call("POST", "/v1/oauth/clients", &admin, create.clone())
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    {
        let _me = hearthloom_core::store::enter_viewer(&format!("key:{}", admin_row.id));
        state.store.vault_unlock(5);
    }
    let response = send(
        &state,
        call("POST", "/v1/oauth/clients", &admin, create.clone()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let made = body_json(response).await;
    assert!(made["client_id"].as_str().unwrap().starts_with("hlc_"));
    assert!(made["client_secret"].as_str().unwrap().starts_with("hlcs_"));
    assert_eq!(made["mcp_url"], "https://node.example/mcp");
    assert_eq!(made["authorization_server"], BASE);
    // a key bound to no agent is refused
    let response = send(
        &state,
        call(
            "POST",
            "/v1/oauth/clients",
            &admin,
            json!({"key_id": admin_row.id, "kind": "chatgpt"}),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let listed =
        body_json(send(&state, call("GET", "/v1/oauth/clients", &admin, json!({}))).await).await;
    assert_eq!(listed["enabled"], true);
    assert_eq!(listed["clients"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains("client_secret"));
}

#[test]
fn test_embers_cant_publish_the_oauth_documents() {
    use crate::plugins::valid_publish_path;
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/OAuth-Authorization-Server",
        "/.well-known/openid-configuration",
    ] {
        assert!(!valid_publish_path(path), "{path}");
    }
    assert!(valid_publish_path("/.well-known/security.txt"));
}

#[tokio::test]
async fn test_the_core_documents_win_over_the_ember_route() {
    let (state, _tmp, _) = node();
    // off: the node's own route answers (404), never the embers' catch-all
    set_test_base(None);
    let response = send(&state, get("/.well-known/oauth-authorization-server", None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    set_test_base(Some(BASE));
    let response = send(&state, get("/.well-known/oauth-authorization-server", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
}

/// WHAT COUNTS, AND AGAINST WHOM (`within_limit`): an authenticated
/// client against itself; a request that fails to authenticate against
/// its address — which, past its limit, is told to wait, while the real
/// client from that same address still goes on; the consent page only
/// for requests without the owner's sign-in.
#[tokio::test]
async fn test_the_token_and_authorize_endpoints_are_rate_limited() {
    let (state, _tmp, session) = node();
    count_limits_here();
    let (_, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "chatgpt", None);
    let refresh = [("grant_type", "refresh_token"), ("refresh_token", "hlor_x")];
    let mut statuses = Vec::new();
    for _ in 0..(PER_CLIENT + 1) {
        let response = send(&state, token_post(&refresh, Some((&id, &secret)))).await;
        statuses.push(response.status());
    }
    assert!(statuses[..PER_CLIENT as usize]
        .iter()
        .all(|s| *s == StatusCode::BAD_REQUEST));
    assert_eq!(statuses.last(), Some(&StatusCode::TOO_MANY_REQUESTS));
    // someone without its secret never uses up a client's turn
    let (other, other_secret) = client(&state, &key_id, "chatgpt", None);
    let mut last = StatusCode::OK;
    for _ in 0..(PER_ADDRESS + 1) {
        last = send(&state, token_post(&refresh, Some((&other, "hlcs_not_it"))))
            .await
            .status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let real = send(&state, token_post(&refresh, Some((&other, &other_secret)))).await;
    assert_eq!(
        real.status(),
        StatusCode::BAD_REQUEST,
        "authenticated: it goes on"
    );
    // the owner's own browser never waits at the consent page
    let consent = format!("/oauth/authorize?{}", authorize_query(&id, CHATGPT, &[]));
    for _ in 0..(PER_ADDRESS + 1) {
        let page = send(&state, get(&consent, Some(&session))).await;
        assert_eq!(page.status(), StatusCode::OK);
    }
    let mut last = StatusCode::OK;
    for _ in 0..(PER_ADDRESS + 1) {
        last = send(&state, get(&consent, None)).await.status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

/// Behind a proxy on this machine the address that proxy added last to
/// X-Forwarded-For is the caller's; a caller that reached the socket
/// itself is its own address, whatever it says.
#[test]
fn test_behind_a_local_proxy_the_forwarded_address_counts() {
    let at = |socket: &str| {
        let mut extensions = axum::http::Extensions::new();
        extensions.insert(axum::extract::ConnectInfo(
            socket.parse::<std::net::SocketAddr>().unwrap(),
        ));
        extensions
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        "203.0.113.9, 198.51.100.7".parse().unwrap(),
    );
    assert_eq!(
        remote_address(&headers, &at("127.0.0.1:5000")),
        "198.51.100.7"
    );
    assert_eq!(remote_address(&headers, &at("[::1]:5000")), "198.51.100.7");
    assert_eq!(
        remote_address(&headers, &at("198.51.100.20:5000")),
        "198.51.100.20"
    );
    assert_eq!(
        remote_address(&HeaderMap::new(), &at("127.0.0.1:5000")),
        "127.0.0.1"
    );
    headers.insert("x-forwarded-for", "not an address".parse().unwrap());
    assert_eq!(remote_address(&headers, &at("127.0.0.1:5000")), "127.0.0.1");
}

/// A CODE REDEEMED TWICE AT ONCE GIVES NOTHING: a redemption that arrives
/// while the first is still being exchanged is refused and noted, and the
/// exchange under way then revokes what it issued instead of handing it
/// over (RFC 6749 §4.1.2).
#[tokio::test]
async fn test_a_code_used_twice_at_once_gives_nothing() {
    let (state, _tmp, session) = node();
    let (_, key_id, _) = connection(&state);
    let (id, secret) = client(&state, &key_id, "chatgpt", None);
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let key = digest_hex(&code);
    // the first exchange under way (what it marks before it issues)
    codes().lock().unwrap().get_mut(&key).unwrap().used = Some(String::new());
    let replay = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(replay.status(), StatusCode::BAD_REQUEST);
    assert!(codes().lock().unwrap()[&key].replayed);
    // that exchange, run now with the comeback noted, hands nothing over
    codes().lock().unwrap().get_mut(&key).unwrap().used = None;
    let first = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(first.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(first).await["error"], "invalid_grant");
    // and an ordinary code still exchanges
    let code = approve(&state, &session, &id, CHATGPT, &[]).await;
    let fine = exchange(&state, (&id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(fine.status(), StatusCode::OK);
}

/// The owner's admin key with the vault open for it: (its secret).
fn owner_key_vault_open(state: &AppState) -> String {
    let (row, secret) = state
        .store
        .create_api_key(&owner(), "cli", &["admin".into()], None)
        .unwrap();
    let _me = hearthloom_core::store::enter_viewer(&format!("key:{}", row.id));
    state.store.vault_unlock(5);
    secret
}

async fn owner_post(state: &AppState, secret: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let response = send(
        state,
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    let status = response.status();
    (status, body_json(response).await)
}

/// CONNECTING CHATGPT, END TO END: the connection's answer carries its
/// OAuth client (the secret once) and never the key; ChatGPT signs in
/// through the consent page and reaches /mcp; replacing the key keeps the
/// client and ends its tokens (one more sign-in, nothing to paste); a new
/// client replaces the old one on request; revoking the connection ends
/// it all.
#[tokio::test]
async fn test_a_chatgpt_connection_signs_in_end_to_end() {
    let (state, _tmp, session) = node();
    let admin = owner_key_vault_open(&state);
    let (status, made) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        json!({"name": "ChatGPT", "client": "chatgpt", "reach": "everything_but_health",
               "may_propose": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let agent = made["connection"]["id"].as_str().unwrap().to_string();
    assert_eq!(made["connection"]["sign_in"], "oauth");
    assert!(made["key"]["id"].is_string());
    assert!(
        made["key"].get("secret").is_none(),
        "an OAuth app never gets the key"
    );
    let client_id = made["oauth"]["client_id"].as_str().unwrap().to_string();
    let secret = made["oauth"]["client_secret"].as_str().unwrap().to_string();
    assert_eq!(made["oauth"]["kind"], "chatgpt");
    assert_eq!(made["oauth"]["authorization_server"], BASE);
    assert_eq!(made["mcp_url"], format!("{BASE}/mcp"));
    assert_eq!(made["setup"]["auth"], "oauth");
    let steps = made["setup"]["steps"].to_string();
    assert!(
        steps.contains(&client_id) && steps.contains("Add custom MCP server"),
        "{steps}"
    );
    assert!(!steps.contains("coming in this release"));

    // ChatGPT signs in and reaches /mcp
    let code = approve(&state, &session, &client_id, CHATGPT, &[]).await;
    let response = exchange(&state, (&client_id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::OK);
    let tokens = body_json(response).await;
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::OK
    );

    // the list shows the client, never a secret
    let listed = send(
        &state,
        Request::builder()
            .uri(format!("/v1/agents/connections/{agent}"))
            .header("authorization", format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let shown = body_json(listed).await;
    assert_eq!(shown["oauth_clients"][0]["client_id"], client_id, "{shown}");
    assert!(!shown.to_string().contains(&secret));
    assert!(shown["setup"]["steps"].to_string().contains(&client_id));

    // a new key: the same client, its tokens ended, one more sign-in
    let (status, replaced) = owner_post(
        &state,
        &admin,
        &format!("/v1/agents/connections/{agent}/key"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replaced}");
    assert_eq!(replaced["oauth"]["client_id"], client_id);
    assert!(replaced["oauth"]["client_secret"].is_null());
    assert!(replaced["key"].get("secret").is_none());
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let refreshed = send(
        &state,
        token_post(
            &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
            Some((&client_id, &secret)),
        ),
    )
    .await;
    assert_eq!(refreshed.status(), StatusCode::BAD_REQUEST);
    let code = approve(&state, &session, &client_id, CHATGPT, &[]).await;
    let response = exchange(&state, (&client_id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::OK);
    let access = body_json(response).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::OK
    );

    // a new client on request: the old one stops at once
    let (status, rotated) = owner_post(
        &state,
        &admin,
        &format!("/v1/agents/connections/{agent}/key"),
        json!({"new_client": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let new_id = rotated["oauth"]["client_id"].as_str().unwrap().to_string();
    let new_secret = rotated["oauth"]["client_secret"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_id, client_id);
    assert!(state.store.oauth_client_live(&client_id).unwrap().is_none());
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let code = approve(&state, &session, &new_id, CHATGPT, &[]).await;
    let response = exchange(&state, (&new_id, &new_secret), &code, CHATGPT, VERIFIER).await;
    let access = body_json(response).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::OK
    );

    // revoking the connection revokes its client and ends its tokens
    let (status, out) = owner_post(
        &state,
        &admin,
        &format!("/v1/agents/connections/{agent}/revoke"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["oauth_clients_revoked"], 1);
    assert!(state.store.oauth_client_live(&new_id).unwrap().is_none());
    assert_eq!(
        send(&state, mcp(Some(&access))).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

/// Who signs in how when OAuth is on: Claude with OAuth by default (or the
/// key, when asked), Claude Code and Codex with the key unless asked,
/// another client only with its one registered address.
#[tokio::test]
async fn test_each_app_signs_in_its_own_way() {
    let (state, _tmp, _) = node();
    let admin = owner_key_vault_open(&state);
    let connect = |name: &str, extra: Value| {
        let mut body = json!({"name": name, "reach": "all"});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    };
    let (_, claude) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect("Claude", json!({"client": "claude"})),
    )
    .await;
    assert_eq!(claude["oauth"]["kind"], "claude", "{claude}");
    assert!(
        claude["setup"]["steps"]
            .to_string()
            .contains("Advanced settings"),
        "{}",
        claude["setup"]
    );
    let (_, keyed) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect(
            "Claude (key)",
            json!({"client": "claude", "sign_in": "key"}),
        ),
    )
    .await;
    assert!(
        keyed["key"]["secret"].is_string() && keyed["oauth"].is_null(),
        "{keyed}"
    );
    let (_, code) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect("Code", json!({"client": "claude_code"})),
    )
    .await;
    assert!(
        code["key"]["secret"].is_string() && code["oauth"].is_null(),
        "{code}"
    );
    let (_, local) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect("Codex", json!({"client": "codex", "sign_in": "oauth"})),
    )
    .await;
    assert_eq!(local["oauth"]["kind"], "local", "{local}");
    assert!(local["setup"]["snippet"]
        .as_str()
        .unwrap()
        .contains("[mcp_servers.hearthloom.oauth]"));
    let (status, refused) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect("Other", json!({"client": "other", "sign_in": "oauth"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, _) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect(
            "Other",
            json!({"client": "other", "sign_in": "oauth",
                                 "redirect_uri": "http://app.example/cb"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, other) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        connect(
            "Other",
            json!({"client": "other", "sign_in": "oauth",
                                 "redirect_uri": "https://app.example/cb"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    assert_eq!(other["oauth"]["redirect_uri"], "https://app.example/cb");
    // a connection that reads nothing yet has no key and no client
    let (_, none) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        json!({"name": "Later", "client": "chatgpt", "reach": "none"}),
    )
    .await;
    assert!(none["key"].is_null() && none["oauth"].is_null(), "{none}");
    assert_eq!(state.store.oauth_clients().unwrap().len(), 3);
}

/// ASK OVER OAUTH: a ChatGPT connection with Ask on signs in through the
/// consent page, sees `ask` beside the memory tools, and its question is
/// answered RESTRICTED (the fixed system prompt, nothing of the record
/// but what its reach admits) — the token stands for the connection's
/// key, so it asks as that key would.
#[tokio::test(flavor = "multi_thread")]
async fn test_a_chatgpt_connection_with_ask_asks_restricted() {
    let (mut state, _tmp, session) = node();
    let script = std::sync::Arc::new(crate::ask_restricted_tests::Script::default());
    state.llm = Some(script.clone());
    let admin = owner_key_vault_open(&state);
    let (status, made) = owner_post(
        &state,
        &admin,
        "/v1/agents/connections",
        json!({"name": "ChatGPT", "client": "chatgpt", "reach": "all",
               "ask": true, "asks_per_day": 5}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["connection"]["ask"], true);
    let client_id = made["oauth"]["client_id"].as_str().unwrap().to_string();
    let secret = made["oauth"]["client_secret"].as_str().unwrap().to_string();
    let code = approve(&state, &session, &client_id, CHATGPT, &[]).await;
    let response = exchange(&state, (&client_id, &secret), &code, CHATGPT, VERIFIER).await;
    assert_eq!(response.status(), StatusCode::OK);
    let access = body_json(response).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    let listed = body_json(send(&state, mcp(Some(&access))).await).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"ask") && names.contains(&"search"),
        "{listed}"
    );

    script.queue(&[json!({"answer": "Nothing on that yet.", "citations": []})]);
    let from = script.seen_len();
    let reply = body_json(
        send(
            &state,
            mcp_rpc(
                Some(&access),
                "tools/call",
                json!({"name": "ask", "arguments": {"question": "what renews in march?"}}),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(reply["result"]["structuredContent"]["answer"]
        .as_str()
        .unwrap()
        .starts_with("Nothing on that yet."));
    let seen = script.seen_since(from);
    assert!(!seen.is_empty());
    assert!(seen
        .iter()
        .all(|(system, _)| system == crate::rlm::RESTRICTED_SYSTEM_PROMPT));
}
