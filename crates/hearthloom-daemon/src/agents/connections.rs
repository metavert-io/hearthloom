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
//! - reads memory, and proposes memories (into quarantine, for the owner's
//!   yes) only when the owner allowed proposals; never tasks, notes or the
//!   capture door;
//! - may carry Ask (`grants.ask` + `asks_per_day`) — the one permission is
//!   still what it may read: Ask for such a key works within its clearance.
//!
//! The key's secret is shown to the owner ONCE, in the answer that makes
//! it; only its id is kept, on the agent (`agents.key_id`). Only the owner
//! with the vault open makes a connection or replaces its key (it sets a
//! clearance); the owner alone revokes one (a brake never waits on the
//! vault). These routes are off the ember read list and in no key table.

use anyhow::{anyhow, Result};
use hearthloom_core::store::{Access, Actor, AgentIn, AgentRow, ApiKeyRow, Clearance, KeyGrants};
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
/// clearance. The vault never reaches a connection, at any of them.
pub const REACHES: &[&str] = &["none", "everything_but_health", "all", "compartments"];

/// "Everything except health": the compartments it names.
pub const BUT_HEALTH: &[&str] = &["area:family", "area:personal", "area:work"];

/// The environment variable the setup steps keep the key in.
pub const KEY_ENV: &str = "HEARTHLOOM_KEY";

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
    #[serde(default)]
    pub ask: bool,
    #[serde(default)]
    pub asks_per_day: Option<u32>,
    #[serde(default)]
    pub may_propose: bool,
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

/// The node's public https base (`HEARTHLOOM_DASHBOARD_URL` when it is
/// https), with no trailing slash — what a hosted app can reach.
pub fn public_base() -> Option<String> {
    let raw = std::env::var("HEARTHLOOM_DASHBOARD_URL").ok()?;
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    (url.scheme() == "https" && url.host_str().is_some())
        .then(|| url.origin().ascii_serialization())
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

/// How to connect each kind of app, as data (the page and the CLI show
/// it). `key` is the secret when it is being shown (once), else None.
pub fn setup_hints(client: &str, url: &str, public: bool) -> Value {
    let env_line = format!("export {KEY_ENV}=<the key above>");
    let unreachable = (!public).then(|| {
        "This address works only on this machine. An app that runs in the cloud (ChatGPT, \
         Claude on the web or phone) needs this node's public https address \
         (HEARTHLOOM_DASHBOARD_URL)."
            .to_string()
    });
    let (auth, steps, snippet): (&str, Vec<String>, Option<String>) = match client {
        "chatgpt" => (
            "oauth",
            vec![
                "ChatGPT can't send an API key: it signs in with OAuth.".into(),
                "OAuth sign-in: coming in this release.".into(),
                format!("In ChatGPT: Settings → Apps & Connectors → Create, and give it the URL {url}."),
            ],
            None,
        ),
        "claude" => (
            "bearer",
            vec![
                "In Claude: Settings → Connectors → Add custom connector.".into(),
                format!("Server URL: {url}"),
                "Authentication: API key → Authorization: Bearer, and paste the key.".into(),
                "It then works in Claude on the web, the desktop app and your phone.".into(),
            ],
            None,
        ),
        "claude_code" => (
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
        "codex" => (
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
        "env_var": KEY_ENV,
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
    }))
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
        "clients": CLIENTS.iter().map(|(id, label)| json!({"id": id, "label": label})).collect::<Vec<_>>(),
        "reaches": REACHES,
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

/// What the owner is shown once a key is made: the key (once), the MCP
/// address and how to connect the app.
fn shown(state: &AppState, agent: &AgentRow, key: Option<(String, String)>) -> Result<Value> {
    let agent = state
        .store
        .agent(&agent.id)?
        .unwrap_or_else(|| agent.clone());
    let (url, public) = mcp_url();
    let client = agent.config["client"].as_str().unwrap_or("other");
    let note = key.is_none().then(|| {
        format!(
            "{} reads none of your record, so it has no key yet: raise what it can read \
             (hearthloom agents clearance {} --memory all, or on the Agents page), then make its \
             key (hearthloom connections key {})",
            agent.name, agent.name, agent.name
        )
    });
    Ok(json!({
        "connection": view(state, &agent)?,
        "key": key.map(|(id, secret)| json!({"id": id, "secret": secret})),
        "shown_once": true,
        "mcp_url": url,
        "public": public,
        "setup": setup_hints(client, &url, public),
        "note": note,
    }))
}

/// Undo a connection made part way (its creation failed after the agent
/// row was written): nothing of it is left behind.
fn undo(state: &AppState, agent: &AgentRow, actor: &Actor) {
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
    let clearance = reach_clearance(&input.reach, &input.compartments)?;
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
            config: json!({"client": input.client}),
            enabled: Some(true),
        },
    )?;
    let made = (|| -> Result<Option<(String, String)>> {
        state.store.publish_agent_here(
            &agent,
            &super::node_id(state),
            &super::node_name(state),
            false,
            false,
        )?;
        super::clearance::set_clearance(state, &agent.id, &clearance, actor)?;
        if let Some(charter) = &charter {
            state.store.agent_charter_set(actor, &agent.id, charter)?;
        }
        if !super::may_read_memory(state, &agent.id) {
            return Ok(None);
        }
        let grants = grants_for(&agent.id, input.may_propose, input.ask, input.asks_per_day);
        Ok(Some(mint(state, &agent, &grants, actor)?))
    })();
    match made {
        Ok(key) => {
            crate::bus::touch(state, "operational.changed");
            shown(state, &agent, key)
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
    let key = mint(state, agent, &grants, actor)?;
    crate::bus::touch(state, "operational.changed");
    shown(state, agent, Some(key))
}

/// REVOKE A CONNECTION (the caller checked the owner; never the vault — a
/// brake must not wait on an unlock): every key of it revoked, and the
/// agent stopped, so it loses access at once. The agent row and its
/// history stay.
pub fn revoke(state: &AppState, agent: &AgentRow, actor: &Actor) -> Result<Value> {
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
        "stopped": true,
    }))
}
