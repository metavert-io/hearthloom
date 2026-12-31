//! CONNECTED APPS: ChatGPT, Claude, Claude Code, Codex or another MCP
//! client as one of the owner's agents (harness `connection`).
//!
//! A connection IS AN AGENT. It has the clearance (what it may read of the
//! record), the charter (its role), the talk list and boards, and the stop
//! switch every agent has, so the coordination tools work for it unchanged.
//! What differs: Hearthloom never runs it (`Harness::connected_app` — no
//! dispatch, no Ask delegate, no standing order, no envelope, no account
//! seat). It comes in only through its OWN key, which:
//! - is bound to the agent (`grants.agent`), so every request reads under
//!   the agent's CURRENT clearance (`clearance::key_access`) — a stopped
//!   connection's key is refused at the door, a revoked one doesn't verify;
//! - reaches `/mcp` and nothing else (`grants.mcp_only`, enforced in
//!   `KeyGrants::permits`);
//! - reads memory and the kinds of data the owner turned on for it
//!   (`sees`, core store/sees.rs — through `/mcp` alone, never those
//!   routes), and proposes memories, or work for one of the owner's agents
//!   (both into quarantine, for the owner's yes), only when the owner
//!   allowed proposals; never the capture door;
//! - may carry Ask (`grants.ask` + `asks_per_day`) — the one permission is
//!   still what it may read: Ask for such a key works within its clearance.
//!
//! HOW IT SIGNS IN (`sign_in`, kept in the agent's config): with that key
//! (`key` — Claude Code, Codex, any client that sends a header), or with
//! OAuth (`oauth` — ChatGPT always, since it can't send a key; Claude on the
//! web by default), when the node has a public https address. An OAuth
//! connection gets a pre-registered client (oauth.rs) that stands for its
//! key, made in the same call: the app holds the client's id and secret,
//! never the key, and each sign-in needs the owner's yes on the consent
//! page. Replacing the key moves the client onto the new one and ends every
//! token it held (`Store::oauth_clients_repoint` — the app signs in again,
//! nothing to paste) unless the owner asks for a new client; revoking the
//! connection revokes its clients.
//!
//! The key's secret (or the client's, for OAuth) is shown to the owner
//! ONCE, in the answer that makes it; only its id is kept, on the agent
//! (`agents.key_id`). Only the owner
//! with the vault open makes a connection or replaces its key (it sets a
//! clearance); the owner alone revokes one (a brake never waits on the
//! vault). These routes are off the ember read list and in no key table.

use std::collections::HashSet;

use anyhow::{anyhow, Result};
use hearthloom_core::store::{
    redirect_registrable, Access, Actor, AgentIn, AgentRow, ApiKeyRow, Clearance, KeyGrants,
    OAuthClientRow, Sees,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::AppState;

/// The apps a connection can be for: (id, what the owner calls it).
pub const CLIENTS: &[(&str, &str)] = &[
    ("chatgpt", "ChatGPT"),
    ("claude", "Claude (web, desktop, phone)"),
    ("claude_code", "Claude Code"),
    ("codex", "Codex"),
    ("other", "Another MCP client"),
];

/// The reach presets offered when connecting — every one an existing
/// clearance and a set of switches (`reach_sees`). The vault never reaches
/// a connection, at any of them.
pub const REACHES: &[&str] = &["none", "everything_but_health", "all", "compartments"];

/// "Everything except health": the compartments it names.
pub const BUT_HEALTH: &[&str] = &["area:family", "area:personal", "area:work"];

/// The environment variable the setup steps keep the key in.
pub const KEY_ENV: &str = "HEARTHLOOM_KEY";

/// How a connection signs in: OAuth, or its own key.
pub const SIGN_INS: &[&str] = &["oauth", "key"];

/// Why OAuth isn't offered here.
const OAUTH_OFF: &str = "signing in with OAuth needs this node's public https address \
                         (HEARTHLOOM_DASHBOARD_URL with https) — connect the app to your \
                         cloud node";

/// What the owner asks for when connecting an app.
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectIn {
    pub name: String,
    pub client: String,
    #[serde(default)]
    pub role: Option<String>,
    pub reach: String,
    #[serde(default)]
    pub compartments: Vec<String>,
    /// What it sees beside its memory, kind → level, over what the preset
    /// turns on (core `store/sees.rs`).
    #[serde(default)]
    pub sees: Option<Value>,
    #[serde(default)]
    pub ask: bool,
    #[serde(default)]
    pub asks_per_day: Option<u32>,
    #[serde(default)]
    pub may_propose: bool,
    /// `oauth` or `key`; left out, ChatGPT and (where OAuth is on) Claude
    /// sign in with OAuth, every other app with the key.
    #[serde(default)]
    pub sign_in: Option<String>,
    /// Another MCP client signing in with OAuth: the one exact https
    /// address its sign-ins return to.
    #[serde(default)]
    pub redirect_uri: Option<String>,
}

/// What a replaced key carries (each left out keeps what the old key had).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KeyIn {
    #[serde(default)]
    pub ask: Option<bool>,
    #[serde(default)]
    pub asks_per_day: Option<u32>,
    #[serde(default)]
    pub may_propose: Option<bool>,
    /// An OAuth connection: a new client (id and secret, shown once) in
    /// place of the old one, which is revoked — for when the client's
    /// secret got out. Left out, the client stays and the app signs in again.
    #[serde(default)]
    pub new_client: bool,
}

fn oauth_on() -> bool {
    crate::oauth::public_base().is_some()
}

/// How a connection for `client` signs in, from what the owner asked
/// (`asked`): checked before anything is written.
pub fn sign_in_for(client: &str, asked: Option<&str>) -> Result<&'static str> {
    let asked = asked.map(str::trim).filter(|a| !a.is_empty());
    match (client, asked) {
        ("chatgpt", Some("key")) => {
            Err(anyhow!("ChatGPT can't send a key: it signs in with OAuth"))
        }
        (_, Some("key")) => Ok("key"),
        ("chatgpt", None) | (_, Some("oauth")) => {
            if oauth_on() {
                Ok("oauth")
            } else if client == "chatgpt" {
                Err(anyhow!("ChatGPT signs in with OAuth, and {OAUTH_OFF}"))
            } else {
                Err(anyhow!("{}", capitalized(OAUTH_OFF)))
            }
        }
        ("claude", None) => Ok(if oauth_on() { "oauth" } else { "key" }),
        (_, None) => Ok("key"),
        (_, Some(other)) => Err(anyhow!(
            "sign_in must be one of {} (not {other:?})",
            SIGN_INS.join(", ")
        )),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// How a connection signs in, as kept on its agent (one made before sign-in
/// was kept: OAuth for ChatGPT, else the key).
pub fn sign_in_of(agent: &AgentRow) -> &'static str {
    match agent.config["sign_in"].as_str() {
        Some("oauth") => "oauth",
        Some(_) => "key",
        None if agent.config["client"].as_str() == Some("chatgpt") => "oauth",
        None => "key",
    }
}

/// The OAuth client kind an app's client is made as — which fixes where its
/// sign-ins may return to (core `redirect_allowed`).
fn oauth_kind(client: &str) -> &'static str {
    match client {
        "chatgpt" => "chatgpt",
        "claude" => "claude",
        "claude_code" | "codex" => "local",
        _ => "other",
    }
}

fn client_label(client: &str) -> Option<&'static str> {
    CLIENTS
        .iter()
        .find(|(id, _)| *id == client)
        .map(|(_, l)| *l)
}

/// The clearance a reach preset stands for (checked like any the owner
/// sets on the Agents page).
pub fn reach_clearance(reach: &str, compartments: &[String]) -> Result<Clearance> {
    let raw = match reach {
        "none" => json!({"memory": "none"}),
        "all" => json!({"memory": "all"}),
        "everything_but_health" => json!({"memory": "compartments", "compartments": BUT_HEALTH}),
        "compartments" => {
            if compartments.is_empty() {
                return Err(anyhow!(
                    "choose at least one compartment (area:<area>, source:<name>, project:<Project name>)"
                ));
            }
            json!({"memory": "compartments", "compartments": compartments})
        }
        other => {
            return Err(anyhow!(
                "reach must be one of {} (not {other:?})",
                REACHES.join(", ")
            ))
        }
    };
    if reach != "compartments" && !compartments.is_empty() {
        return Err(anyhow!("compartments are only for reach: compartments"));
    }
    Clearance::check(&raw)
}

/// What a preset turns on beside the memory: "everything but the vault"
/// means EVERY kind there is, with or without health; a narrower one
/// decides nothing, so each kind is off until the owner says yes.
pub fn reach_sees(reach: &str) -> Sees {
    match reach {
        "all" | "everything_but_health" => Sees::everything(),
        _ => Sees::default(),
    }
}

/// Which preset a clearance reads as (for the list): one of `REACHES`.
pub fn reach_of(clearance: &Clearance) -> &'static str {
    use hearthloom_core::store::MemoryLevel;
    match clearance.memory {
        MemoryLevel::None => "none",
        MemoryLevel::All => "all",
        MemoryLevel::Compartments => {
            let mut held: Vec<&str> = clearance.compartments.iter().map(String::as_str).collect();
            held.sort_unstable();
            if held == BUT_HEALTH {
                "everything_but_health"
            } else {
                "compartments"
            }
        }
    }
}

/// THE GRANTS OF A CONNECTION'S KEY: bound to its agent, memory read (or
/// propose, when the owner allows it), no tasks, notes or capture, `/mcp`
/// only, Ask as the owner chose.
pub fn grants_for(
    agent_id: &str,
    may_propose: bool,
    ask: bool,
    asks_per_day: Option<u32>,
) -> KeyGrants {
    KeyGrants {
        memory: if may_propose {
            Access::Write
        } else {
            Access::Read
        },
        tasks: Access::None,
        notes: Access::None,
        capture: false,
        ask,
        asks_per_day: ask.then_some(asks_per_day).flatten(),
        agent: Some(agent_id.to_string()),
        mcp_only: true,
        ..Default::default()
    }
}

/// The node's public https base (`https://host[:port]`, from
/// `HEARTHLOOM_DASHBOARD_URL`), what a hosted app can reach — the same one
/// the OAuth server and MCP's links use.
pub fn public_base() -> Option<String> {
    crate::oauth::public_base()
}

/// This machine's own dashboard address (loopback).
fn local_base() -> String {
    format!(
        "http://127.0.0.1:{}",
        std::env::var("HEARTHLOOM_PORT").unwrap_or_else(|_| "43278".into())
    )
}

/// The MCP endpoint an app is given, and whether it is public.
pub fn mcp_url() -> (String, bool) {
    match public_base() {
        Some(base) => (format!("{base}/mcp"), true),
        None => (format!("{}/mcp", local_base()), false),
    }
}

/// An OAuth client as the owner is shown it: its id, its secret only in
/// the answer that made it, and where the app signs in.
fn oauth_shown(client: &OAuthClientRow, secret: Option<&str>) -> Value {
    let base = public_base();
    json!({
        "client_id": client.client_id,
        "client_secret": secret,
        "kind": client.kind,
        "redirect_uri": client.redirect_uri,
        "authorization_server": base,
        "mcp_url": base.as_deref().map(|b| format!("{b}/mcp")),
        "created_at": client.created_at,
        "last_used_at": client.last_used_at,
    })
}

/// How to connect each kind of app, as data (the page and the CLI show
/// it). `oauth` is the connection's OAuth client (`oauth_shown`) when it
/// signs in with OAuth; its secret is there only when it was just made.
pub fn setup_hints(
    client: &str,
    url: &str,
    public: bool,
    sign_in: &str,
    oauth: Option<&Value>,
) -> Value {
    let env_line = format!("export {KEY_ENV}=<the key above>");
    let unreachable = (!public).then(|| {
        "This address works only on this machine. An app that runs in the cloud (ChatGPT, \
         Claude on the web or phone) needs this node's public https address \
         (HEARTHLOOM_DASHBOARD_URL)."
            .to_string()
    });
    let client_id = oauth
        .and_then(|o| o["client_id"].as_str())
        .unwrap_or("<its client ID>")
        .to_string();
    let secret_line = if oauth.is_some_and(|o| o["client_secret"].is_string()) {
        "the client secret above (shown once)".to_string()
    } else {
        "the client secret you were shown when the client was made (lost it? replace the key \
         with --new-client for a new one)"
            .to_string()
    };
    let consent = "Hearthloom's sign-in page opens: sign in as yourself if asked, read what \
                   the app may read, and press Allow.";
    let (auth, steps, snippet): (&str, Vec<String>, Option<String>) = match (client, sign_in) {
        ("chatgpt", _) => (
            "oauth",
            vec![
                "ChatGPT signs in with OAuth (it can't send a key). Add it on chatgpt.com, in a \
                 browser: Plugins → + → Add custom MCP server."
                    .into(),
                format!("MCP server URL: {url}"),
                format!(
                    "Authentication: OAuth, with this connection's own OAuth client — client ID \
                     {client_id}, and {secret_line}. Hearthloom already accepts ChatGPT's \
                     sign-in return addresses: nothing to register."
                ),
                format!("Create it. {consent}"),
                "In a chat, choose it with @ or from the + menu. By default ChatGPT asks you \
                 before each tool that writes (proposing a memory, a message, a board entry); \
                 reading doesn't ask."
                    .into(),
            ],
            None,
        ),
        ("claude", "oauth") => (
            "oauth",
            vec![
                "In Claude (claude.ai, in a browser): Settings → Connectors → Add custom \
                 connector."
                    .into(),
                format!("Server URL: {url}"),
                format!(
                    "Open Advanced settings: OAuth Client ID {client_id}, OAuth Client Secret \
                     {secret_line}."
                ),
                format!("Add it, then Connect. {consent}"),
                "It then works in Claude on the web, the desktop app and your phone.".into(),
            ],
            None,
        ),
        ("claude", _) => (
            "bearer",
            vec![
                "In Claude: Settings → Connectors → Add custom connector.".into(),
                format!("Server URL: {url}"),
                "Authentication: API key → Authorization: Bearer, and paste the key.".into(),
                "It then works in Claude on the web, the desktop app and your phone.".into(),
            ],
            None,
        ),
        ("claude_code", "oauth") => (
            "oauth",
            vec![
                "Add the server with its OAuth client (local or user scope — never --scope \
                 project). Claude Code asks for the client secret: give it "
                    .to_string()
                    + &secret_line
                    + ".",
                format!("Then run /mcp in Claude Code and sign in: {consent}"),
            ],
            Some(format!(
                "claude mcp add --transport http hearthloom {url} --client-id {client_id} \
                 --client-secret --callback-port 8080"
            )),
        ),
        ("claude_code", _) => (
            "bearer",
            vec![
                format!("Keep the key in your shell's environment, never in a shared file: {env_line}"),
                "Then add the server (local or user scope — never --scope project, which writes \
                 the key into the repository's .mcp.json):"
                    .into(),
            ],
            Some(format!(
                "claude mcp add --transport http hearthloom {url} --header \"Authorization: Bearer ${KEY_ENV}\""
            )),
        ),
        ("codex", "oauth") => (
            "oauth",
            vec![
                format!(
                    "Add this to ~/.codex/config.toml with {secret_line} in place of <secret> — \
                     the file then holds that secret, so on a shared machine use the key instead."
                ),
                format!("Then run: codex mcp login hearthloom — {consent}"),
            ],
            Some(format!(
                "[mcp_servers.hearthloom]\nurl = \"{url}\"\n\n[mcp_servers.hearthloom.oauth]\n\
                 client_id = \"{client_id}\"\nclient_secret = \"<secret>\""
            )),
        ),
        ("codex", _) => (
            "bearer",
            vec![
                format!("Keep the key in your shell's environment: {env_line}"),
                "Then add this to ~/.codex/config.toml (Codex reads the key from the variable):"
                    .into(),
            ],
            Some(format!(
                "[mcp_servers.hearthloom]\nurl = \"{url}\"\nbearer_token_env_var = \"{KEY_ENV}\""
            )),
        ),
        (_, "oauth") => {
            let server = oauth
                .and_then(|o| o["authorization_server"].as_str())
                .unwrap_or("<this node>")
                .to_string();
            let back = oauth
                .and_then(|o| o["redirect_uri"].as_str())
                .unwrap_or("<the address you registered>")
                .to_string();
            (
                "oauth",
                vec![
                    format!("MCP server URL (streamable HTTP): {url}"),
                    format!(
                        "OAuth 2.1 authorization server: {server} (metadata at \
                         {server}/.well-known/oauth-authorization-server) — authorization \
                         code with PKCE S256; the client authenticates with client_secret_basic \
                         or client_secret_post."
                    ),
                    format!("Client ID {client_id}, and {secret_line}."),
                    format!("Sign-ins return only to {back}. {consent}"),
                ],
                None,
            )
        }
        _ => (
            "bearer",
            vec![
                format!("MCP server URL (streamable HTTP): {url}"),
                "Send the key as the header Authorization: Bearer <key>. Keep it in an \
                 environment variable or the app's secret store, never in a shared file."
                    .into(),
            ],
            None,
        ),
    };
    json!({
        "client": client,
        "label": client_label(client).unwrap_or("Another MCP client"),
        "auth": auth,
        "env_var": (auth == "bearer").then_some(KEY_ENV),
        "steps": steps,
        "snippet": snippet,
        "public": public,
        "note": unreachable,
    })
}

/// Every connection this node holds (connected-app agents configured here).
fn connections(state: &AppState) -> Result<Vec<AgentRow>> {
    Ok(state
        .store
        .agents()?
        .into_iter()
        .filter(super::is_connected_app)
        .collect())
}

/// A connection by its id, or a name only one connection has.
pub fn find(state: &AppState, wanted: &str) -> Result<AgentRow> {
    let wanted = wanted.trim();
    let all = connections(state)?;
    if let Some(a) = all.iter().find(|a| a.id == wanted) {
        return Ok(a.clone());
    }
    let named: Vec<&AgentRow> = all
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [one] => Ok((*one).clone()),
        _ => Err(anyhow!(
            "no such connected app (give its id, or a name only one has)"
        )),
    }
}

/// Every key minted for this agent, newest first (its current one, and
/// any older one still on file).
fn keys_of(state: &AppState, agent: &AgentRow) -> Result<Vec<ApiKeyRow>> {
    Ok(state
        .store
        .list_api_keys()?
        .into_iter()
        .filter(|k| {
            agent.key_id.as_deref() == Some(k.id.as_str())
                || k.grants
                    .as_ref()
                    .is_some_and(|g| g.agent.as_deref() == Some(agent.id.as_str()))
        })
        .collect())
}

/// One connection for the owner — never its key's secret (the store
/// keeps only a hash).
pub fn view(state: &AppState, agent: &AgentRow) -> Result<Value> {
    let clearance = state
        .store
        .agent_clearance(&agent.id)
        .unwrap_or_else(|_| Clearance::nothing());
    let key = agent
        .key_id
        .as_deref()
        .and_then(|id| state.store.api_key(id).ok().flatten());
    let grants = key.as_ref().and_then(|k| k.grants.clone());
    let live_key = key.as_ref().is_some_and(|k| k.revoked_at.is_none());
    let client = agent.config["client"].as_str().unwrap_or("other");
    let charter = state.store.agent_charter(&agent.id).unwrap_or_default();
    Ok(json!({
        "id": agent.id,
        "name": agent.name,
        "client": client,
        "client_label": client_label(client).unwrap_or("Another MCP client"),
        "role": charter.role,
        "reach": reach_of(&clearance),
        "compartments": clearance.compartments,
        "says": clearance.describe(),
        "sees": super::looks::sees_json(state, &agent.id),
        // whole, so a change of its memory keeps its talk list and boards
        "clearance": clearance,
        "ask": grants.as_ref().is_some_and(|g| g.ask),
        "asks_per_day": grants.as_ref().and_then(|g| g.asks_per_day),
        "may_propose": grants.as_ref().is_some_and(|g| g.memory.can_write()),
        "created_at": agent.created_at,
        "key": key.as_ref().map(|k| json!({
            "id": k.id, "created_at": k.created_at, "last_used_at": k.last_used_at,
            "revoked_at": k.revoked_at,
        })),
        "last_used_at": key.as_ref().and_then(|k| k.last_used_at.clone()),
        "stopped": state.store.agent_stopped(&agent.id),
        "revoked": !live_key,
        "sign_in": sign_in_of(agent),
        "oauth_clients": oauth_clients_of(state, agent)?
            .iter()
            .filter(|c| c.revoked_at.is_none())
            .map(|c| oauth_shown(c, None))
            .collect::<Vec<_>>(),
    }))
}

/// Every OAuth client made for one of this connection's keys, revoked or
/// not, newest first.
fn oauth_clients_of(state: &AppState, agent: &AgentRow) -> Result<Vec<OAuthClientRow>> {
    let keys: HashSet<String> = keys_of(state, agent)?.into_iter().map(|k| k.id).collect();
    Ok(state
        .store
        .oauth_clients()?
        .into_iter()
        .filter(|c| keys.contains(&c.key_id))
        .collect())
}

/// One connection for the owner, with how to connect it (no secret).
pub fn show(state: &AppState, agent: &AgentRow) -> Result<Value> {
    let mut out = view(state, agent)?;
    let (url, public) = mcp_url();
    let client = agent.config["client"].as_str().unwrap_or("other");
    let oauth = out["oauth_clients"].get(0).cloned();
    out["mcp_url"] = json!(url);
    out["setup"] = setup_hints(client, &url, public, sign_in_of(agent), oauth.as_ref());
    Ok(out)
}

/// Every connection, for the owner.
pub fn list(state: &AppState) -> Result<Value> {
    let rows: Vec<Value> = connections(state)?
        .iter()
        .map(|a| view(state, a))
        .collect::<Result<_>>()?;
    let (url, public) = mcp_url();
    Ok(json!({
        "connections": rows,
        "mcp_url": url,
        "public": public,
        "oauth": oauth_on(),
        "clients": CLIENTS.iter().map(|(id, label)| json!({"id": id, "label": label})).collect::<Vec<_>>(),
        "reaches": REACHES,
        // the kinds of data and what each preset turns on: the form is made
        // of these
        "kinds": hearthloom_core::store::SEEN_KINDS,
        "but_health": BUT_HEALTH,
        "reach_sees": REACHES.iter()
            .map(|r| (r.to_string(), json!(reach_sees(r).levels())))
            .collect::<serde_json::Map<String, Value>>(),
    }))
}

/// Mint the connection's key (replacing any it holds) and return
/// `(key id, secret)` — the secret only to show the owner once.
fn mint(
    state: &AppState,
    agent: &AgentRow,
    grants: &KeyGrants,
    actor: &Actor,
) -> Result<(String, String)> {
    if !super::may_read_memory(state, &agent.id) {
        return Err(anyhow!(
            "{} is cleared for none of your record, so it gets no key — raise what it can read \
             first (hearthloom agents clearance {} --memory all, or on the Agents page)",
            agent.name,
            agent.name
        ));
    }
    let (row, secret) = state.store.create_api_key_scoped(
        actor,
        &format!("agent:{}", agent.name),
        &[],
        None,
        Some(grants),
    )?;
    for old in keys_of(state, agent)? {
        if old.id != row.id && old.revoked_at.is_none() {
            let _ = state.store.revoke_api_key(actor, &old.id);
        }
    }
    state
        .store
        .set_agent_credentials(&agent.id, Some(&row.id), None)?;
    Ok((row.id, secret))
}

/// Make the OAuth client a connection signs in with, for its key `key_id`.
/// Returns it and its secret (the only time the secret is available).
fn make_client(
    state: &AppState,
    agent: &AgentRow,
    key_id: &str,
    actor: &Actor,
) -> Result<(OAuthClientRow, String)> {
    let client = agent.config["client"].as_str().unwrap_or("other");
    state.store.oauth_client_create(
        actor,
        key_id,
        oauth_kind(client),
        agent.config["redirect_uri"].as_str(),
        Some(&agent.name),
    )
}

/// What the owner is shown once a key is made: the key (once) — or, for a
/// connection that signs in with OAuth, its client (the secret once, when
/// the client is new) and never the key, which the app doesn't need —
/// the MCP address and how to connect the app.
fn shown(
    state: &AppState,
    agent: &AgentRow,
    key: Option<(String, String)>,
    oauth: Option<(OAuthClientRow, Option<String>)>,
) -> Result<Value> {
    let agent = state
        .store
        .agent(&agent.id)?
        .unwrap_or_else(|| agent.clone());
    let (url, public) = mcp_url();
    let client = agent.config["client"].as_str().unwrap_or("other");
    let sign_in = sign_in_of(&agent);
    let note = key.is_none().then(|| {
        format!(
            "{} reads none of your record, so it has no key yet: raise what it can read \
             (hearthloom agents clearance {} --memory all, or on the Agents page), then make its \
             key (hearthloom connections key {})",
            agent.name, agent.name, agent.name
        )
    });
    let oauth = oauth.map(|(row, secret)| oauth_shown(&row, secret.as_deref()));
    Ok(json!({
        "connection": view(state, &agent)?,
        "key": key.map(|(id, secret)| if sign_in == "oauth" {
            json!({"id": id})
        } else {
            json!({"id": id, "secret": secret})
        }),
        "oauth": oauth,
        "shown_once": true,
        "mcp_url": url,
        "public": public,
        "setup": setup_hints(client, &url, public, sign_in, oauth.as_ref()),
        "note": note,
    }))
}

/// Undo a connection made part way (its creation failed after the agent
/// row was written): nothing of it is left behind.
fn undo(state: &AppState, agent: &AgentRow, actor: &Actor) {
    if let Ok(clients) = oauth_clients_of(state, agent) {
        for client in clients {
            let _ = state.store.oauth_client_revoke(actor, &client.client_id);
        }
    }
    if let Ok(Some(held)) = state.store.agent(&agent.id) {
        if let Some(key) = &held.key_id {
            let _ = state.store.revoke_api_key(actor, key);
        }
    }
    let _ = state.store.publish_agent_here(
        agent,
        &super::node_id(state),
        &super::node_name(state),
        true,
        true,
    );
    let _ = state.store.delete_agent(actor, &agent.id);
}

/// CONNECT AN APP (the caller checked the owner and the open vault): the
/// agent made with its harness, client, clearance and charter — each
/// through the store's own path and stamp — and its key minted. Returns
/// the key's secret ONCE.
pub fn create(state: &AppState, input: &ConnectIn, actor: &Actor) -> Result<Value> {
    let name = input.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(anyhow!(
            "give the connection a name (what you'll call the app here)"
        ));
    }
    if client_label(&input.client).is_none() {
        return Err(anyhow!(
            "client must be one of {} (not {:?})",
            CLIENTS
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
                .join(", "),
            input.client
        ));
    }
    // names are how the owner (and the coordination tools) find agents
    if super::all_agents(state)
        .iter()
        .any(|(a, _)| a.name.eq_ignore_ascii_case(&name))
    {
        return Err(anyhow!(
            "an agent named {name:?} already exists — choose another name"
        ));
    }
    let sign_in = sign_in_for(&input.client, input.sign_in.as_deref())?;
    let redirect = input
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    match (input.client == "other" && sign_in == "oauth", redirect) {
        (true, None) => {
            return Err(anyhow!(
                "another MCP client signing in with OAuth needs the one exact https address its \
                 sign-ins return to (redirect_uri)"
            ))
        }
        (true, Some(uri)) if !redirect_registrable(uri) => {
            return Err(anyhow!(
                "redirect_uri must be one exact https address with no fragment"
            ))
        }
        (false, Some(_)) => {
            return Err(anyhow!(
                "redirect_uri is only for another MCP client signing in with OAuth (the other \
                 apps' return addresses are fixed)"
            ))
        }
        _ => {}
    }
    let clearance = reach_clearance(&input.reach, &input.compartments)?;
    let sees = match &input.sees {
        Some(chosen) => reach_sees(&input.reach).with(&Sees::check(chosen)?),
        None => reach_sees(&input.reach),
    };
    let charter = match input
        .role
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        Some(role) => Some(
            hearthloom_core::store::Charter::default()
                .merged(&json!({"role": role, "ask_may_use": false}))?,
        ),
        None => None,
    };
    // the key's grants are checked before anything is written, so a grant
    // this build refuses (Ask for an agent's key, before Ask's restricted
    // mode) leaves nothing behind
    grants_for("ag_check", input.may_propose, input.ask, input.asks_per_day)
        .validate()
        .map_err(|e| anyhow!("its key can't be made: {e:#}"))?;
    let agent = state.store.save_agent(
        actor,
        None,
        &AgentIn {
            name,
            harness: "connection".into(),
            config: match redirect {
                Some(uri) => {
                    json!({"client": input.client, "sign_in": sign_in, "redirect_uri": uri})
                }
                None => json!({"client": input.client, "sign_in": sign_in}),
            },
            enabled: Some(true),
        },
    )?;
    type Made = Option<((String, String), Option<(OAuthClientRow, Option<String>)>)>;
    let made = (|| -> Result<Made> {
        state.store.publish_agent_here(
            &agent,
            &super::node_id(state),
            &super::node_name(state),
            false,
            false,
        )?;
        // before its clearance: one that reads no memory keeps its key only
        // for what is on here
        if sees != Sees::default() {
            state.store.agent_sees_set(actor, &agent.id, &sees)?;
        }
        super::clearance::set_clearance(state, &agent.id, &clearance, actor)?;
        if let Some(charter) = &charter {
            state.store.agent_charter_set(actor, &agent.id, charter)?;
        }
        if !super::may_read_memory(state, &agent.id) {
            return Ok(None);
        }
        let grants = grants_for(&agent.id, input.may_propose, input.ask, input.asks_per_day);
        let key = mint(state, &agent, &grants, actor)?;
        let oauth = if sign_in == "oauth" {
            let (row, secret) = make_client(state, &agent, &key.0, actor)?;
            Some((row, Some(secret)))
        } else {
            None
        };
        Ok(Some((key, oauth)))
    })();
    match made {
        Ok(made) => {
            crate::bus::touch(state, "operational.changed");
            let (key, oauth) = match made {
                Some((key, oauth)) => (Some(key), oauth),
                None => (None, None),
            };
            shown(state, &agent, key, oauth)
        }
        Err(err) => {
            undo(state, &agent, actor);
            Err(err)
        }
    }
}

/// Replace a connection's key (the caller checked the owner and the open
/// vault): what is left out keeps what the old key had. The new secret is
/// returned ONCE; the old key stops working at once.
pub fn replace_key(
    state: &AppState,
    agent: &AgentRow,
    input: &KeyIn,
    actor: &Actor,
) -> Result<Value> {
    let held = agent
        .key_id
        .as_deref()
        .and_then(|id| state.store.api_key(id).ok().flatten())
        .and_then(|k| k.grants);
    let ask = input
        .ask
        .unwrap_or_else(|| held.as_ref().is_some_and(|g| g.ask));
    let asks_per_day = input
        .asks_per_day
        .or_else(|| held.as_ref().and_then(|g| g.asks_per_day));
    let may_propose = input
        .may_propose
        .unwrap_or_else(|| held.as_ref().is_some_and(|g| g.memory.can_write()));
    let grants = grants_for(&agent.id, may_propose, ask, asks_per_day);
    grants
        .validate()
        .map_err(|e| anyhow!("its key can't be made: {e:#}"))?;
    let oauth = sign_in_of(agent) == "oauth";
    if oauth && !oauth_on() {
        return Err(anyhow!(
            "{} signs in with OAuth, and {OAUTH_OFF}",
            agent.name
        ));
    }
    let key = mint(state, agent, &grants, actor)?;
    let client = if oauth {
        let older: Vec<String> = keys_of(state, agent)?
            .into_iter()
            .map(|k| k.id)
            .filter(|id| *id != key.0)
            .collect();
        if input.new_client {
            for old in oauth_clients_of(state, agent)? {
                if old.revoked_at.is_none() && old.key_id != key.0 {
                    state.store.oauth_client_revoke(actor, &old.client_id)?;
                }
            }
        }
        let moved = if input.new_client {
            Vec::new()
        } else {
            state.store.oauth_clients_repoint(actor, &older, &key.0)?
        };
        match moved.first() {
            Some(id) => state
                .store
                .oauth_client(id)?
                .map(|row| (row, None::<String>)),
            None => {
                let (row, secret) = make_client(state, agent, &key.0, actor)?;
                Some((row, Some(secret)))
            }
        }
    } else {
        None
    };
    crate::bus::touch(state, "operational.changed");
    shown(state, agent, Some(key), client)
}

/// REVOKE A CONNECTION (the caller checked the owner; never the vault — a
/// brake must not wait on an unlock): every key of it revoked, and the
/// agent stopped, so it loses access at once. The agent row and its
/// history stay.
pub fn revoke(state: &AppState, agent: &AgentRow, actor: &Actor) -> Result<Value> {
    let mut clients_revoked = 0;
    for client in oauth_clients_of(state, agent)? {
        if client.revoked_at.is_none()
            && state.store.oauth_client_revoke(actor, &client.client_id)?
        {
            clients_revoked += 1;
        }
    }
    let mut revoked = 0;
    for key in keys_of(state, agent)? {
        if key.revoked_at.is_none() {
            state.store.revoke_api_key(actor, &key.id)?;
            revoked += 1;
        }
    }
    if !state.store.agent_stopped(&agent.id) {
        super::supervision::stop(state, agent, "its connection was revoked", actor)?;
    }
    crate::bus::touch(state, "operational.changed");
    Ok(json!({
        "connection": view(state, agent)?,
        "keys_revoked": revoked,
        "oauth_clients_revoked": clients_revoked,
        "stopped": true,
    }))
}
