//! The node's OAuth 2.1 authorization server, for MCP clients that sign in
//! instead of holding an API key (ChatGPT can't send one; claude.ai,
//! Claude Code and Codex may choose OAuth too).
//!
//! - ON only when the node has a public https base (`HEARTHLOOM_DASHBOARD_URL`
//!   with https): every route here answers 404 otherwise, and OAuth access
//!   tokens are not accepted.
//! - Pre-registered confidential clients only (no dynamic registration):
//!   the owner makes a client for one connection's agent-bound key
//!   (`POST /v1/oauth/clients`, owner + vault open) and pastes its id and
//!   secret into the app. Its kind fixes where a sign-in may return to
//!   (core `redirect_allowed`); a bad client or address shows an error
//!   page and NEVER redirects.
//! - Authorization code + PKCE S256 only; codes are single-use, live ten
//!   minutes, and stay in this process's memory. Access tokens live an
//!   hour; refresh tokens rotate, and an old one coming back revokes its
//!   whole family. Every authorization response carries `iss` (RFC 9207).
//! - A token stands for its client's key: `auth_middleware` looks it up
//!   on every request (never cached) and gives the request that key's
//!   claims, but such a request reaches ONLY `/mcp`.
//! - Consent needs the owner's signed-in session. A top-level GET from
//!   another site may render the page but changes nothing; the decision is
//!   a same-origin POST carrying a token bound to the session and to the
//!   request's parameters.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use hearthloom_core::store::Actor;
use hearthloom_core::store::{
    base64url, random_secret, redirect_allowed, OAuthClientRow, OAuthGrant, RefreshOutcome,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::http::{ApiError, AuthInfo};
use crate::AppState;

/// The scopes this server knows. `mcp` is what every token holds;
/// `offline_access` is advertised because ChatGPT asks for refresh tokens
/// only when it is. No OpenID scopes: ChatGPT requests every advertised one.
const SCOPES: &[&str] = &["mcp", "offline_access"];

/// How long an authorization code may wait to be exchanged.
const CODE_SECS: u64 = 600;

/// How long a consent page's decision token stays good.
const CONSENT_SECS: u64 = 900;

/* ————— where this node is ————— */

#[cfg(test)]
thread_local! {
    /// Tests set the public base here (None inside = OAuth off) instead of
    /// the process-wide environment, which other tests read too.
    static TEST_BASE: std::cell::RefCell<Option<Option<String>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TEST_LIMITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Rate limits count on this test thread (they're off for every other test).
#[cfg(test)]
pub(crate) fn count_limits_here() {
    TEST_LIMITS.with(|on| on.set(true));
}

#[cfg(test)]
pub(crate) fn set_test_base(base: Option<&str>) {
    TEST_BASE.with(|b| *b.borrow_mut() = Some(base.map(String::from)));
}

/// The test base this thread holds (None = none set: the environment's).
#[cfg(test)]
pub(crate) fn test_base_held() -> Option<Option<String>> {
    TEST_BASE.with(|b| b.borrow().clone())
}

/// Hold a test base on this thread until the guard drops, then put back
/// what it held — `scoped::spawn_blocking` carries the caller's onto a
/// pool thread that other tests reuse.
#[cfg(test)]
pub(crate) fn enter_test_base(held: Option<Option<String>>) -> TestBaseGuard {
    TestBaseGuard(TEST_BASE.with(|b| std::mem::replace(&mut *b.borrow_mut(), held)))
}

#[cfg(test)]
pub(crate) struct TestBaseGuard(Option<Option<String>>);

#[cfg(test)]
impl Drop for TestBaseGuard {
    fn drop(&mut self) {
        let before = self.0.take();
        TEST_BASE.with(|b| *b.borrow_mut() = before);
    }
}

/// The node's public https origin (`https://host[:port]`, no path), from
/// `HEARTHLOOM_DASHBOARD_URL`. None = OAuth is off.
pub(crate) fn public_base() -> Option<String> {
    #[cfg(test)]
    if let Some(set) = TEST_BASE.with(|b| b.borrow().clone()) {
        return set;
    }
    base_of(&std::env::var("HEARTHLOOM_DASHBOARD_URL").ok()?)
}

/// `https://host[:port]` of an https address with a host and no user
/// name or password; None for anything else.
pub(crate) fn base_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url.trim()).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    })
}

/// The MCP endpoint every token is for (RFC 8707 `resource`).
fn mcp_resource(base: &str) -> String {
    format!("{base}/mcp")
}

/// Does a `resource` a client sent name this node's MCP endpoint? A
/// trailing slash is forgiven (the user may have pasted one).
fn resource_ok(base: &str, resource: &str) -> bool {
    resource.strip_suffix('/').unwrap_or(resource) == mcp_resource(base)
}

/// The `WWW-Authenticate` a request to `/mcp` without a usable token gets
/// while OAuth is on (RFC 9728 §5.1). None = OAuth off.
pub(crate) fn www_authenticate(token_presented: bool) -> Option<String> {
    let base = public_base()?;
    let metadata = format!("{base}/.well-known/oauth-protected-resource/mcp");
    Some(if token_presented {
        format!("Bearer error=\"invalid_token\", resource_metadata=\"{metadata}\"")
    } else {
        format!("Bearer resource_metadata=\"{metadata}\"")
    })
}

/// Is this a token this server issues as an access token? (Checked
/// before the lookup only to skip it for everything else.)
pub(crate) fn looks_like_access_token(token: &str) -> bool {
    token.starts_with("hloa_")
}

/// Paths the middleware lets through before any sign-in: each
/// authenticates the client itself (or, for the consent page, checks the
/// owner's session itself).
pub(crate) fn is_pre_auth(path: &str) -> bool {
    matches!(path, "/oauth/authorize" | "/oauth/token" | "/oauth/revoke")
}

/// The consent page's GET: a top-level navigation from the client's site
/// (ChatGPT, claude.ai). THE BROWSER RULE lets it through to RENDER only;
/// everything that changes anything is the same-origin POST.
pub(crate) fn is_consent_view(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::GET && path == "/oauth/authorize"
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

/* ————— metadata (RFC 9728, RFC 8414) ————— */

pub async fn protected_resource() -> Response {
    let Some(base) = public_base() else {
        return not_found();
    };
    (
        [(header::CACHE_CONTROL, "public, max-age=300")],
        Json(json!({
            "resource": mcp_resource(&base),
            "authorization_servers": [base],
            "scopes_supported": SCOPES,
            "bearer_methods_supported": ["header"],
            "resource_name": "Hearthloom",
        })),
    )
        .into_response()
}

pub async fn authorization_server() -> Response {
    let Some(base) = public_base() else {
        return not_found();
    };
    (
        [(header::CACHE_CONTROL, "public, max-age=300")],
        Json(json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/oauth/authorize"),
            "token_endpoint": format!("{base}/oauth/token"),
            "revocation_endpoint": format!("{base}/oauth/revoke"),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
            "revocation_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
            "scopes_supported": SCOPES,
            "authorization_response_iss_parameter_supported": true,
        })),
    )
        .into_response()
}

/* ————— rate limits (in memory, per client and per address) ————— */

/// WHAT COUNTS, AND AGAINST WHOM: nothing a caller can do without a
/// client's secret or the owner's sign-in ever uses up that client's or
/// the owner's turn. A token or revoke request counts against its client
/// only once it authenticated as that client (`PER_CLIENT`); one that
/// fails to counts against its address, and an address past
/// `PER_ADDRESS` failures is told to wait — but a request from it that
/// authenticates still goes on, since an address can be shared (a proxy,
/// a NAT) with the real client. The consent page counts only requests
/// without the owner's sign-in, per address. (Codes, client secrets and
/// tokens are long random strings: the limits brake load and noise, they
/// are not what keeps them unguessable.)
///
/// One more request under `key`; false once `max` were made in the
/// current `window`. A restart forgets the counts (a brake, not a ledger).
fn within_limit(key: &str, max: u32, window: Duration) -> bool {
    // tests share one process and one "unknown" address: only the test of
    // the limits counts (`count_limits_here`)
    #[cfg(test)]
    if !TEST_LIMITS.with(|on| on.get()) {
        return true;
    }
    static COUNTS: OnceLock<Mutex<HashMap<String, (Instant, u32)>>> = OnceLock::new();
    let mut all = COUNTS.get_or_init(Default::default).lock().unwrap();
    let now = Instant::now();
    if all.len() > 10_000 {
        all.retain(|_, (start, _)| now.duration_since(*start) < window);
    }
    let entry = all.entry(key.to_string()).or_insert((now, 0));
    if now.duration_since(entry.0) >= window {
        *entry = (now, 0);
    }
    entry.1 += 1;
    entry.1 <= max
}

const PER_ADDRESS: u32 = 60;
const PER_CLIENT: u32 = 30;
const MINUTE: Duration = Duration::from_secs(60);

/// Where a request came from: on Fly (where the socket is the edge
/// proxy's) the address the proxy says it served; behind a proxy on this
/// machine — the socket a loopback address: `tailscale serve`, a tunnel,
/// a reverse proxy — the address that proxy added last to
/// X-Forwarded-For, so its callers don't all share one address; else the
/// socket's. A local proxy that passes a caller's own X-Forwarded-For on
/// unchanged lets the caller pick the address here: it chooses only what
/// its failures count against (`within_limit`).
fn remote_address(headers: &HeaderMap, extensions: &axum::http::Extensions) -> String {
    if std::env::var("FLY_APP_NAME").is_ok_and(|v| !v.is_empty()) {
        if let Some(ip) = headers
            .get("fly-client-ip")
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.parse::<std::net::IpAddr>().is_ok())
        {
            return ip.to_string();
        }
    }
    let socket = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    if socket.is_some_and(|ip| ip.is_loopback()) {
        if let Some(ip) = forwarded_last(headers) {
            return ip.to_string();
        }
    }
    socket.map_or_else(|| "unknown".to_string(), |ip| ip.to_string())
}

/// The last address in X-Forwarded-For (the one the nearest proxy added),
/// if it reads as one.
fn forwarded_last(headers: &HeaderMap) -> Option<std::net::IpAddr> {
    let last = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|v| !v.is_empty())?;
    last.parse::<std::net::IpAddr>()
        .ok()
        .or_else(|| last.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
}

/* ————— authorization codes (in memory) ————— */

struct PendingCode {
    client_id: String,
    key_id: String,
    redirect_uri: String,
    challenge: String,
    scope: String,
    resource: Option<String>,
    made: Instant,
    /// Set once exchanged: the family it started, revoked if the code
    /// comes back (RFC 6749 §4.1.2); empty while the exchange is under way.
    used: Option<String>,
    /// The code came back while its exchange was under way: that exchange
    /// revokes what it issued instead of handing it over.
    replayed: bool,
}

fn codes() -> &'static Mutex<HashMap<String, PendingCode>> {
    static CODES: OnceLock<Mutex<HashMap<String, PendingCode>>> = OnceLock::new();
    CODES.get_or_init(Default::default)
}

fn digest_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/* ————— the consent token ————— */

/// This process's key for consent tokens: random, never stored, so a
/// restart ends every consent page still open (sign-ins start again).
fn consent_key() -> &'static [u8] {
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| {
        random_secret("", 32)
            .expect("the system gives randomness")
            .into_bytes()
    })
}

fn consent_mac(session: &str, at: u64, request: &AuthorizeRequest) -> Vec<u8> {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<Sha256>::new_from_slice(consent_key()).expect("any key length");
    for part in [
        "consent",
        &digest_hex(session),
        &at.to_string(),
        &request.client_id,
        &request.redirect_uri,
        &request.code_challenge,
        request.state.as_deref().unwrap_or(""),
        &request.scope,
        request.resource.as_deref().unwrap_or(""),
    ] {
        mac.update(part.as_bytes());
        mac.update(&[0]);
    }
    mac.finalize().into_bytes().to_vec()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn consent_token(session: &str, request: &AuthorizeRequest) -> String {
    let at = unix_now();
    format!("{at}.{}", base64url(&consent_mac(session, at, request)))
}

fn consent_token_ok(token: &str, session: &str, request: &AuthorizeRequest) -> bool {
    let Some((at, mac)) = token.split_once('.') else {
        return false;
    };
    let Ok(at) = at.parse::<u64>() else {
        return false;
    };
    let now = unix_now();
    if at > now || now - at > CONSENT_SECS {
        return false;
    }
    same(
        mac.as_bytes(),
        base64url(&consent_mac(session, at, request)).as_bytes(),
    )
}

/* ————— the authorization request ————— */

/// Parameters of a form or query, refusing one given twice (RFC 6749 §3.1).
fn params(raw: &str) -> Result<HashMap<String, String>, String> {
    let pairs: Vec<(String, String)> =
        serde_urlencoded::from_str(raw).map_err(|_| "the request couldn't be read".to_string())?;
    let mut out = HashMap::new();
    for (name, value) in pairs {
        if out.insert(name.clone(), value).is_some() {
            return Err(format!("{name} was given more than once"));
        }
    }
    Ok(out)
}

/// A checked authorization request.
#[derive(Clone)]
struct AuthorizeRequest {
    client: OAuthClientRow,
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    scope: String,
    resource: Option<String>,
}

/// What can go wrong with a request, and whether it may be told to the
/// client (only once the client and its redirect address are known good).
enum Refusal {
    /// An error page; never a redirect.
    Page(StatusCode, String),
    /// Back to the client with an error code.
    Redirect {
        redirect_uri: String,
        error: &'static str,
        description: String,
        state: Option<String>,
    },
}

/// A PKCE value: 43–128 characters of the unreserved set (RFC 7636 §4.1).
fn pkce_shaped(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~'))
}

/// The scope a token gets: the known scopes asked for, `mcp` always.
fn granted_scope(asked: Option<&str>) -> String {
    let mut scope = vec!["mcp"];
    if asked.is_some_and(|a| a.split(' ').any(|s| s == "offline_access")) {
        scope.push("offline_access");
    }
    scope.join(" ")
}

fn check_request(
    state: &AppState,
    base: &str,
    p: &HashMap<String, String>,
) -> Result<AuthorizeRequest, Refusal> {
    let page = |why: &str| Refusal::Page(StatusCode::BAD_REQUEST, why.to_string());
    let client_id = p
        .get("client_id")
        .ok_or_else(|| page("The app didn't say which client it is (no client_id)."))?;
    let client = state
        .store
        .oauth_client_live(client_id)
        .ok()
        .flatten()
        .ok_or_else(|| {
            page("This Hearthloom doesn't know that app, or its connection was revoked.")
        })?;
    let redirect_uri = p
        .get("redirect_uri")
        .ok_or_else(|| page("The app didn't say where to return to (no redirect_uri)."))?;
    if !redirect_allowed(&client.kind, client.redirect_uri.as_deref(), redirect_uri) {
        return Err(page(
            "The app asked to return somewhere this connection isn't allowed to send you. \
             Nothing was shared.",
        ));
    }
    let state_param = p.get("state").cloned();
    let back = |error: &'static str, description: &str| Refusal::Redirect {
        redirect_uri: redirect_uri.clone(),
        error,
        description: description.to_string(),
        state: state_param.clone(),
    };
    if p.get("response_type").map(String::as_str) != Some("code") {
        return Err(back(
            "unsupported_response_type",
            "only response_type=code is supported",
        ));
    }
    let challenge = p
        .get("code_challenge")
        .filter(|c| pkce_shaped(c))
        .ok_or_else(|| back("invalid_request", "a PKCE code_challenge is required"))?;
    if p.get("code_challenge_method").map(String::as_str) != Some("S256") {
        return Err(back(
            "invalid_request",
            "code_challenge_method must be S256",
        ));
    }
    let resource = p.get("resource").cloned();
    if let Some(r) = &resource {
        if !resource_ok(base, r) {
            return Err(back(
                "invalid_target",
                "resource must be this node's MCP endpoint",
            ));
        }
    }
    Ok(AuthorizeRequest {
        client: client.clone(),
        client_id: client.client_id,
        redirect_uri: redirect_uri.clone(),
        code_challenge: challenge.clone(),
        state: state_param,
        scope: granted_scope(p.get("scope").map(String::as_str)),
        resource: resource.map(|_| mcp_resource(base)),
    })
}

/// `uri` with `pairs` appended to its query.
fn with_query(uri: &str, pairs: &[(&str, &str)]) -> String {
    match reqwest::Url::parse(uri) {
        Ok(mut url) => {
            {
                let mut query = url.query_pairs_mut();
                for (k, v) in pairs {
                    query.append_pair(k, v);
                }
            }
            url.to_string()
        }
        Err(_) => uri.to_string(),
    }
}

/// Send the browser back to the client (a 303: the decision was a POST).
fn redirect_to(uri: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(uri) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn refusal_response(refusal: Refusal, base: &str) -> Response {
    match refusal {
        Refusal::Page(status, why) => page(status, "This sign-in can't go on", &esc(&why), None),
        Refusal::Redirect {
            redirect_uri,
            error,
            description,
            state,
        } => {
            let mut pairs = vec![
                ("error", error),
                ("error_description", description.as_str()),
            ];
            if let Some(s) = &state {
                pairs.push(("state", s));
            }
            pairs.push(("iss", base));
            redirect_to(&with_query(&redirect_uri, &pairs))
        }
    }
}

/* ————— pages ————— */

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The origin a form may be sent on to (CSP `form-action` also governs the
/// redirect after the POST).
fn origin_of(uri: &str) -> Option<String> {
    let url = reqwest::Url::parse(uri).ok()?;
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// A server-rendered page in the dashboard's style: its stylesheet, no
/// script at all, never framed.
fn page(status: StatusCode, title: &str, body_html: &str, form_to: Option<&str>) -> Response {
    let form_action = match form_to {
        Some(origin) => format!("'self' {origin}"),
        None => "'none'".to_string(),
    };
    let csp = format!(
        "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
         form-action {form_action}; frame-ancestors 'none'; base-uri 'none'"
    );
    let html = format!(
        "<!doctype html>\n<html lang=\"en\" data-theme=\"night\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title} · Hearthloom</title>\n<link rel=\"stylesheet\" href=\"/assets/app.css\">\n</head>\n\
         <body>\n<main style=\"max-width:520px; margin:var(--s7) auto; padding:0 var(--s4)\">\n\
         <div class=\"person-card\">\n<span class=\"eyebrow\">hearthloom</span>\n\
         <h2 class=\"pm-name\">{title}</h2>\n{body_html}\n</div>\n</main>\n</body>\n</html>\n",
        title = esc(title),
    );
    let mut response = (status, Html(html)).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "chatgpt" => "ChatGPT",
        "claude" => "Claude",
        "local" => "An app on your computer (Claude Code, Codex…)",
        _ => "Another app",
    }
}

/// The connection's name and what it may read, in plain words.
fn describe_connection(state: &AppState, client: &OAuthClientRow) -> (String, String) {
    use hearthloom_core::store::MemoryLevel;
    let key = state.store.api_key(&client.key_id).ok().flatten();
    let agent_id = key
        .as_ref()
        .and_then(|k| k.grants.as_ref())
        .and_then(|g| g.agent.clone());
    let agent = agent_id
        .as_deref()
        .and_then(|id| state.store.agent(id).ok().flatten());
    let name = agent
        .as_ref()
        .map(|a| a.name.clone())
        .or_else(|| key.as_ref().map(|k| k.name.clone()))
        .unwrap_or_else(|| client.name.clone());
    let reach = match agent_id.as_deref() {
        None => "What its key allows.".to_string(),
        Some(id) if state.store.agent_stopped(id) => {
            "Nothing while this connection is stopped — start it again on the Agents page."
                .to_string()
        }
        Some(id) => match state.store.agent_clearance(id) {
            Ok(c) if matches!(c.memory, MemoryLevel::All) => {
                "Every memory except the vault. Not your agents and their jobs, live notes or goals, and of your tasks only the ones you give it."
                    .to_string()
            }
            Ok(c)
                if matches!(c.memory, MemoryLevel::Compartments) && !c.compartments.is_empty() =>
            {
                let parts: Vec<String> = c
                    .compartments
                    .iter()
                    .map(|label| match label.split_once(':') {
                        Some(("area", area)) => format!("your {area} life"),
                        Some(("source", source)) => format!("what came from {source}"),
                        Some(("project", project)) => format!("the project {project}"),
                        _ => label.clone(),
                    })
                    .collect();
                format!("Only {} — never the vault.", parts.join(", "))
            }
            _ => "Nothing from your record yet: choose what it may read on the Agents page."
                .to_string(),
        },
    };
    (name, reach)
}

fn host_of(uri: &str) -> String {
    reqwest::Url::parse(uri)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_string(),
            })
        })
        .unwrap_or_else(|| uri.to_string())
}

fn consent_page(state: &AppState, request: &AuthorizeRequest, session: &str) -> Response {
    let (name, reach) = describe_connection(state, &request.client);
    let hidden = |field: &str, value: &str| {
        format!(
            "<input type=\"hidden\" name=\"{field}\" value=\"{}\">",
            esc(value)
        )
    };
    let mut fields = vec![
        hidden("client_id", &request.client_id),
        hidden("redirect_uri", &request.redirect_uri),
        hidden("response_type", "code"),
        hidden("code_challenge", &request.code_challenge),
        hidden("code_challenge_method", "S256"),
        hidden("scope", &request.scope),
        hidden("consent", &consent_token(session, request)),
    ];
    if let Some(s) = &request.state {
        fields.push(hidden("state", s));
    }
    if let Some(r) = &request.resource {
        fields.push(hidden("resource", r));
    }
    let body = format!(
        "<p><b>{kind}</b> wants to use your Hearthloom as the connection <b>{name}</b>.</p>\n\
         <p class=\"meta\">It may read: {reach}<br>Anything it asks to add waits for your OK.</p>\n\
         <p>After you decide, you go back to<br><b style=\"font-size:var(--step-2)\">{host}</b></p>\n\
         <p class=\"meta\">Only approve if you just started connecting this app yourself.</p>\n\
         <form method=\"post\" action=\"/oauth/authorize\">\n{fields}\n\
         <p><button class=\"btn\" type=\"submit\" name=\"decision\" value=\"approve\">Approve</button>\n\
         <button class=\"btn ghost\" type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></p>\n\
         </form>",
        kind = esc(kind_label(&request.client.kind)),
        name = esc(&name),
        reach = esc(&reach),
        host = esc(&host_of(&request.redirect_uri)),
        fields = fields.join("\n"),
    );
    page(
        StatusCode::OK,
        "Connect an app",
        &body,
        origin_of(&request.redirect_uri).as_deref(),
    )
}

/// The owner's live session, from the cookie.
fn session_of(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().strip_prefix("hl_session="))
        .next()?
        .to_string();
    state
        .store
        .session_user(&token)
        .ok()
        .flatten()
        .map(|_| token)
}

/// A signed-out browser at the consent page. Self-hosted with a password:
/// to the dashboard's sign-in, which brings it back here (`next`). Hosted
/// (the provisioner signs the owner in and lands on `/`): a page asking to
/// sign in in this browser, then Continue. No sign-in on this node at all:
/// refused — consent needs one.
fn sign_in_first(state: &AppState, raw_query: &str) -> Response {
    let here = format!("/oauth/authorize?{raw_query}");
    if !state.auth_locked.load(std::sync::atomic::Ordering::Relaxed) {
        return page(
            StatusCode::FORBIDDEN,
            "Set up a sign-in first",
            "<p>This Hearthloom has no sign-in, so it can't tell that you are its owner. \
             Protect it with a password first (the dashboard's setup), then connect the app again.</p>",
            None,
        );
    }
    if crate::provisioner::secret().is_none() {
        let next: String = form_urlencoded_component(&here);
        let mut response = StatusCode::SEE_OTHER.into_response();
        if let Ok(value) = HeaderValue::from_str(&format!("/?next={next}")) {
            response.headers_mut().insert(header::LOCATION, value);
        }
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    page(
        StatusCode::OK,
        "Sign in first",
        &format!(
            "<p>Sign in to your Hearthloom in this browser, then press Continue.</p>\n\
             <p><a class=\"btn ghost\" href=\"/\" target=\"_blank\" rel=\"noopener\">open Hearthloom to sign in</a>\n\
             <a class=\"btn\" href=\"{}\">Continue</a></p>",
            esc(&here)
        ),
        None,
    )
}

/// Percent-encode for a query value.
fn form_urlencoded_component(text: &str) -> String {
    serde_urlencoded::to_string([("v", text)])
        .map(|s| s.trim_start_matches("v=").to_string())
        .unwrap_or_default()
}

/// GET /oauth/authorize — check the request, and show the consent page to
/// the signed-in owner. Changes nothing.
pub async fn authorize_get(State(state): State<AppState>, req: axum::extract::Request) -> Response {
    let Some(base) = public_base() else {
        return not_found();
    };
    // the owner's own browser is never told to wait; anyone else's
    // requests count against their address (`within_limit`)
    let session = session_of(&state, req.headers());
    let address = remote_address(req.headers(), req.extensions());
    if session.is_none() && !within_limit(&format!("authorize:addr:{address}"), PER_ADDRESS, MINUTE)
    {
        return page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins",
            "<p>Wait a minute, then try again.</p>",
            None,
        );
    }
    let raw = req.uri().query().unwrap_or("").to_string();
    let p = match params(&raw) {
        Ok(p) => p,
        Err(why) => return refusal_response(Refusal::Page(StatusCode::BAD_REQUEST, why), &base),
    };
    let request = match check_request(&state, &base, &p) {
        Ok(r) => r,
        Err(refusal) => return refusal_response(refusal, &base),
    };
    match session {
        Some(session) => consent_page(&state, &request, &session),
        None => sign_in_first(&state, &raw),
    }
}

/// Did the page on this node send this POST? Browsers say so in
/// Sec-Fetch-Site; one that doesn't must send an Origin that is this
/// node's. Neither → refused.
fn same_origin_post(headers: &HeaderMap, base: &str) -> bool {
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        return site == "same-origin";
    }
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    match origin {
        Some(o) => {
            o.eq_ignore_ascii_case(base)
                || o.split_once("://")
                    .is_some_and(|(_, authority)| !host.is_empty() && authority == host)
        }
        None => false,
    }
}

/// POST /oauth/authorize — the owner's decision, from the consent page.
pub async fn authorize_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw: String,
) -> Response {
    let Some(base) = public_base() else {
        return not_found();
    };
    let refused = |why: &str| {
        page(
            StatusCode::FORBIDDEN,
            "This sign-in can't go on",
            &format!("<p>{}</p>", esc(why)),
            None,
        )
    };
    if !same_origin_post(&headers, &base) || crate::http::foreign_browser_request(&headers) {
        return refused("The decision has to come from this Hearthloom's own page.");
    }
    let Some(session) = session_of(&state, &headers) else {
        return refused("Sign in to your Hearthloom in this browser, then connect the app again.");
    };
    let p = match params(&raw) {
        Ok(p) => p,
        Err(why) => return refused(&why),
    };
    let request = match check_request(&state, &base, &p) {
        Ok(r) => r,
        // a bad client or address: still a page, never a redirect
        Err(Refusal::Page(status, why)) => {
            return refusal_response(Refusal::Page(status, why), &base)
        }
        Err(other) => {
            // the page this node rendered never carries a bad request;
            // whoever built this one gets no answer to send on
            let _ = other;
            return refused("That request wasn't one this Hearthloom showed you.");
        }
    };
    let token = p.get("consent").map(String::as_str).unwrap_or("");
    if !consent_token_ok(token, &session, &request) {
        return refused(
            "This page is out of date or wasn't made for this browser. Start connecting the app again.",
        );
    }
    let mut pairs: Vec<(&str, String)> = Vec::new();
    match p.get("decision").map(String::as_str) {
        Some("approve") => {
            let Ok(code) = random_secret("hloc_", 32) else {
                return refused("This Hearthloom couldn't make a sign-in code. Try again.");
            };
            {
                let mut all = codes().lock().unwrap();
                all.retain(|_, c| c.made.elapsed() < Duration::from_secs(CODE_SECS));
                all.insert(
                    digest_hex(&code),
                    PendingCode {
                        client_id: request.client_id.clone(),
                        key_id: request.client.key_id.clone(),
                        redirect_uri: request.redirect_uri.clone(),
                        challenge: request.code_challenge.clone(),
                        scope: request.scope.clone(),
                        resource: request.resource.clone(),
                        made: Instant::now(),
                        used: None,
                        replayed: false,
                    },
                );
            }
            pairs.push(("code", code));
        }
        Some("deny") => {
            pairs.push(("error", "access_denied".into()));
            pairs.push(("error_description", "the owner said no".into()));
        }
        _ => return refused("Choose Approve or Deny."),
    }
    if let Some(s) = &request.state {
        pairs.push(("state", s.clone()));
    }
    pairs.push(("iss", base.clone()));
    let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    redirect_to(&with_query(&request.redirect_uri, &borrowed))
}

/* ————— the token endpoint ————— */

fn token_error(status: StatusCode, error: &str, description: &str) -> Response {
    let mut response = (
        status,
        Json(json!({"error": error, "error_description": description})),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    if status == StatusCode::UNAUTHORIZED {
        headers.insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"hearthloom\""),
        );
    }
    response
}

/// A percent-decoded component of HTTP Basic credentials (RFC 6749 §2.3.1
/// form-encodes the id and secret before joining them).
fn form_decoded(text: &str) -> Option<String> {
    let pairs: Vec<(String, String)> = serde_urlencoded::from_str(&format!("v={text}")).ok()?;
    pairs.into_iter().next().map(|(_, v)| v)
}

/// `token_error`, boxed for an early return (a Response is large).
fn boxed_error(status: StatusCode, error: &str, description: &str) -> Box<Response> {
    Box::new(token_error(status, error, description))
}

/// The client's credentials: HTTP Basic or the form's own fields — one or
/// the other, never both.
fn client_credentials(
    headers: &HeaderMap,
    p: &HashMap<String, String>,
) -> Result<(String, String), Box<Response>> {
    let invalid = || {
        boxed_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "the client couldn't be authenticated",
        )
    };
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Basic ")
                .or_else(|| v.strip_prefix("basic "))
        });
    match basic {
        Some(encoded) => {
            if p.contains_key("client_secret") {
                return Err(boxed_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "send the client's credentials one way only",
                ));
            }
            use base64::Engine;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(encoded.trim())
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .ok_or_else(invalid)?;
            let (id, secret) = decoded.split_once(':').ok_or_else(invalid)?;
            let id = form_decoded(id).ok_or_else(invalid)?;
            let secret = form_decoded(secret).ok_or_else(invalid)?;
            if p.get("client_id").is_some_and(|given| *given != id) {
                return Err(invalid());
            }
            Ok((id, secret))
        }
        None => match (p.get("client_id"), p.get("client_secret")) {
            (Some(id), Some(secret)) => Ok((id.clone(), secret.clone())),
            _ => Err(invalid()),
        },
    }
}

/// Read a small form body (the token and revocation requests).
async fn small_form(
    req: axum::extract::Request,
) -> Result<(HeaderMap, String, HashMap<String, String>), Box<Response>> {
    let (parts, body) = req.into_parts();
    let address = remote_address(&parts.headers, &parts.extensions);
    let bytes = axum::body::to_bytes(body, 16 * 1024).await.map_err(|_| {
        boxed_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the request is too large",
        )
    })?;
    let raw = String::from_utf8(bytes.to_vec()).map_err(|_| {
        boxed_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the request isn't text",
        )
    })?;
    let p = params(&raw)
        .map_err(|why| boxed_error(StatusCode::BAD_REQUEST, "invalid_request", &why))?;
    Ok((parts.headers, address, p))
}

fn tokens_response(issued: &hearthloom_core::store::IssuedTokens) -> Response {
    let mut response = Json(json!({
        "access_token": issued.access_token,
        "token_type": "Bearer",
        "expires_in": issued.expires_in,
        "refresh_token": issued.refresh_token,
        "scope": issued.scope,
    }))
    .into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// POST /oauth/token — authorization_code (PKCE S256) and refresh_token.
pub async fn token(State(state): State<AppState>, req: axum::extract::Request) -> Response {
    let Some(base) = public_base() else {
        return not_found();
    };
    let (headers, address, p) = match small_form(req).await {
        Ok(parts) => parts,
        Err(response) => return *response,
    };
    let slow = || {
        token_error(
            StatusCode::TOO_MANY_REQUESTS,
            "invalid_request",
            "too many requests — wait a minute",
        )
    };
    // authenticated first: only the client counts against itself, and a
    // failure only against its address (`within_limit`)
    let failed = || {
        if within_limit(&format!("token:failed:{address}"), PER_ADDRESS, MINUTE) {
            token_error(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                "the client couldn't be authenticated",
            )
        } else {
            slow()
        }
    };
    let (client_id, secret) = match client_credentials(&headers, &p) {
        Ok(pair) => pair,
        Err(response) => {
            let _ = within_limit(&format!("token:failed:{address}"), PER_ADDRESS, MINUTE);
            return *response;
        }
    };
    let client = match state.store.oauth_client_verify(&client_id, &secret) {
        Ok(Some(client)) => client,
        Ok(None) => return failed(),
        Err(_) => {
            return token_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "the client couldn't be checked",
            )
        }
    };
    if !within_limit(
        &format!("token:client:{}", client.client_id),
        PER_CLIENT,
        MINUTE,
    ) {
        return slow();
    }
    let resource = p.get("resource").cloned();
    if let Some(r) = &resource {
        if !resource_ok(&base, r) {
            return token_error(
                StatusCode::BAD_REQUEST,
                "invalid_target",
                "resource must be this node's MCP endpoint",
            );
        }
    }
    let bad_grant = |why: &str| token_error(StatusCode::BAD_REQUEST, "invalid_grant", why);
    match p.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let (Some(code), Some(redirect_uri), Some(verifier)) =
                (p.get("code"), p.get("redirect_uri"), p.get("code_verifier"))
            else {
                return token_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "code, redirect_uri and code_verifier are required",
                );
            };
            // take the code out under the lock: one exchange per code
            let pending = {
                let mut all = codes().lock().unwrap();
                let key = digest_hex(code);
                match all.get_mut(&key) {
                    None => None,
                    Some(c) if c.made.elapsed() >= Duration::from_secs(CODE_SECS) => {
                        all.remove(&key);
                        None
                    }
                    Some(c) => {
                        if let Some(family) = c.used.clone() {
                            if family.is_empty() {
                                // its exchange is still under way: that one
                                // hands nothing over (`spend`)
                                c.replayed = true;
                                return bad_grant("this code was already used");
                            }
                            // used before: whatever it gave goes too
                            drop(all);
                            let _ = state.store.oauth_revoke_family(&family);
                            return bad_grant("this code was already used");
                        }
                        if c.client_id != client.client_id {
                            // a code that leaked to another client is spent
                            all.remove(&key);
                            return bad_grant("this code isn't this client's");
                        }
                        // mark it before anything else can look at it
                        c.used = Some(String::new());
                        Some((
                            key,
                            c.key_id.clone(),
                            c.redirect_uri.clone(),
                            c.challenge.clone(),
                            c.scope.clone(),
                            c.resource.clone(),
                        ))
                    }
                }
            };
            let Some((key, key_id, held_redirect, challenge, scope, held_resource)) = pending
            else {
                return bad_grant("the code is unknown or has expired");
            };
            // the code spent: by the family it started (Some), or for nothing
            // (None). True when it came back while being exchanged.
            let spend = |family: Option<&str>| -> bool {
                let mut all = codes().lock().unwrap();
                match family {
                    Some(f) => all.get_mut(&key).is_some_and(|c| {
                        c.used = Some(f.to_string());
                        c.replayed
                    }),
                    None => {
                        all.remove(&key);
                        false
                    }
                }
            };
            if *redirect_uri != held_redirect {
                spend(None);
                return bad_grant("redirect_uri doesn't match the sign-in");
            }
            let computed = base64url(&Sha256::digest(verifier.as_bytes()));
            if !pkce_shaped(verifier) || !same(computed.as_bytes(), challenge.as_bytes()) {
                spend(None);
                return bad_grant("the code_verifier doesn't match");
            }
            // a `resource` here and one at the sign-in both had to name this
            // node's MCP endpoint, so they agree whenever both are given
            if key_id != client.key_id {
                spend(None);
                return bad_grant("this connection's key changed since the sign-in");
            }
            let grant = OAuthGrant {
                client_id: client.client_id.clone(),
                key_id,
                scope,
                resource: held_resource.or(resource.map(|_| mcp_resource(&base))),
            };
            match state.store.oauth_issue(&grant, None) {
                Ok(issued) => {
                    if spend(Some(&issued.family)) {
                        // used twice at once: what it gave goes, to both
                        let _ = state.store.oauth_revoke_family(&issued.family);
                        return bad_grant("this code was already used");
                    }
                    tokens_response(&issued)
                }
                Err(_) => {
                    spend(None);
                    token_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        "tokens couldn't be issued",
                    )
                }
            }
        }
        Some("refresh_token") => {
            let Some(refresh) = p.get("refresh_token") else {
                return token_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "refresh_token is required",
                );
            };
            let resource = resource.map(|_| mcp_resource(&base));
            match state
                .store
                .oauth_refresh(&client.client_id, refresh, resource.as_deref())
            {
                Ok(RefreshOutcome::Issued(issued)) => tokens_response(&issued),
                Ok(RefreshOutcome::Reused) => bad_grant(
                    "this refresh token was already used — every token of this sign-in is revoked",
                ),
                Ok(RefreshOutcome::Invalid) => bad_grant("the refresh token isn't valid"),
                Err(_) => token_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    "the refresh couldn't be done",
                ),
            }
        }
        _ => token_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "authorization_code and refresh_token are supported",
        ),
    }
}

/// POST /oauth/revoke (RFC 7009): the client gives up a token. 200 for any
/// token, known or not.
pub async fn revoke(State(state): State<AppState>, req: axum::extract::Request) -> Response {
    if public_base().is_none() {
        return not_found();
    }
    let (headers, address, p) = match small_form(req).await {
        Ok(parts) => parts,
        Err(response) => return *response,
    };
    // as at the token endpoint: a failure counts against its address, an
    // authenticated request against its client (`within_limit`)
    let slow = || {
        token_error(
            StatusCode::TOO_MANY_REQUESTS,
            "invalid_request",
            "too many requests — wait a minute",
        )
    };
    let failed = || {
        if within_limit(&format!("token:failed:{address}"), PER_ADDRESS, MINUTE) {
            token_error(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                "the client couldn't be authenticated",
            )
        } else {
            slow()
        }
    };
    let (client_id, secret) = match client_credentials(&headers, &p) {
        Ok(pair) => pair,
        Err(response) => {
            let _ = within_limit(&format!("token:failed:{address}"), PER_ADDRESS, MINUTE);
            return *response;
        }
    };
    let client = match state.store.oauth_client_verify(&client_id, &secret) {
        Ok(Some(client)) => client,
        _ => return failed(),
    };
    if !within_limit(
        &format!("token:client:{}", client.client_id),
        PER_CLIENT,
        MINUTE,
    ) {
        return slow();
    }
    let Some(token) = p.get("token") else {
        return token_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "token is required",
        );
    };
    if state
        .store
        .oauth_revoke_token(&client.client_id, token)
        .is_err()
    {
        return token_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "temporarily_unavailable",
            "the token couldn't be revoked — try again",
        );
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"revoked": true})),
    )
        .into_response()
}

/* ————— the owner's routes ————— */

#[derive(Deserialize)]
pub struct ClientCreateBody {
    key_id: String,
    kind: String,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

fn client_json(client: &OAuthClientRow, base: Option<&str>) -> Value {
    json!({
        "client_id": client.client_id,
        "kind": client.kind,
        "redirect_uri": client.redirect_uri,
        "key_id": client.key_id,
        "name": client.name,
        "created_at": client.created_at,
        "revoked_at": client.revoked_at,
        "last_used_at": client.last_used_at,
        "mcp_url": base.map(mcp_resource),
        "authorization_server": base,
    })
}

/// POST /v1/oauth/clients — make a client for a connection's key (owner +
/// vault open). The secret is in this answer only.
pub async fn clients_create(
    State(state): State<AppState>,
    axum::Extension(auth): axum::Extension<AuthInfo>,
    Json(body): Json<ClientCreateBody>,
) -> Result<Json<Value>, ApiError> {
    crate::http::require_owner(&auth, "connect an app with OAuth")?;
    crate::http::agents_vault_open(&state)?;
    let base = public_base().ok_or_else(|| {
        ApiError(
            StatusCode::CONFLICT,
            "OAuth needs this node's public https address (HEARTHLOOM_DASHBOARD_URL with https) \
             — use the connection's key instead"
                .into(),
        )
    })?;
    let actor: Actor = crate::http::write_actor(&auth, "human:dashboard".into());
    let (client, secret) = state
        .store
        .oauth_client_create(
            &actor,
            body.key_id.trim(),
            body.kind.trim(),
            body.redirect_uri.as_deref(),
            body.name.as_deref(),
        )
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let mut out = client_json(&client, Some(&base));
    out["client_secret"] = json!(secret);
    Ok(Json(out))
}

/// GET /v1/oauth/clients — the owner's clients (never a secret).
pub async fn clients_list(
    State(state): State<AppState>,
    axum::Extension(auth): axum::Extension<AuthInfo>,
) -> Result<Json<Value>, ApiError> {
    crate::http::require_owner(&auth, "see your OAuth clients")?;
    let base = public_base();
    let clients = state
        .store
        .oauth_clients()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    Ok(Json(json!({
        "enabled": base.is_some(),
        "mcp_url": base.as_deref().map(mcp_resource),
        "authorization_server": base,
        "clients": clients.iter().map(|c| client_json(c, base.as_deref())).collect::<Vec<_>>(),
    })))
}

/// POST /v1/oauth/clients/{id}/revoke — the client and every token it holds.
pub async fn client_revoke(
    State(state): State<AppState>,
    axum::Extension(auth): axum::Extension<AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    crate::http::require_owner(&auth, "revoke an OAuth client")?;
    let actor: Actor = crate::http::write_actor(&auth, "human:dashboard".into());
    let revoked = state
        .store
        .oauth_client_revoke(&actor, &id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    if !revoked {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "no live OAuth client with that id".into(),
        ));
    }
    Ok(Json(json!({"revoked": id})))
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
