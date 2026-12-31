//! `hearthloom connections list|add|show|key|revoke`: chat apps and agents
//! (ChatGPT, Claude, Claude Code, Codex, any MCP client) connected to
//! Hearthloom as agents it never runs — through the HTTP API
//! (`/v1/agents/connections`). Each has one key that reaches only `/mcp`
//! and reads what its clearance allows; the vault never reaches it. An app
//! that signs in with OAuth (ChatGPT; Claude by default where the node has
//! a public https address) gets an OAuth client standing for that key
//! instead, and never the key. Adding one, or replacing its key, needs the
//! owner and the vault unlocked; revoking needs only the owner. A key or a
//! client secret is printed ONCE, on `add` and `key`. What it may read, and its role, change later through
//! `hearthloom agents clearance` / `agents charter`.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::client::Client;

pub enum Op {
    List,
    Show(String),
    Add(AddSpec),
    Key {
        agent: String,
        ask: Option<bool>,
        asks_per_day: Option<u32>,
        may_propose: Option<bool>,
        new_client: bool,
    },
    Revoke {
        agent: String,
        yes: bool,
    },
}

pub struct AddSpec {
    pub name: String,
    pub client: String,
    pub role: Option<String>,
    pub reach: String,
    pub compartments: Vec<String>,
    pub ask: bool,
    pub asks_per_day: Option<u32>,
    pub may_propose: bool,
    pub sign_in: Option<String>,
    pub redirect_uri: Option<String>,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// One path segment, percent-encoded (a name can hold spaces).
fn segment(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn reach_words(c: &Value) -> String {
    match s(c, "reach") {
        "none" => "none of your record".into(),
        "all" => "all memories but the vault".into(),
        "everything_but_health" => "everything except health (work, personal, family)".into(),
        _ => {
            let list: Vec<&str> = c["compartments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str())
                .collect();
            format!("only {}", list.join(", "))
        }
    }
}

fn line(c: &Value) -> String {
    let state = if c["revoked"] == json!(true) {
        "REVOKED"
    } else if c["stopped"] == json!(true) {
        "STOPPED"
    } else {
        "on"
    };
    let sign_in = if s(c, "sign_in") == "oauth" {
        match c["oauth_clients"][0]["client_id"].as_str() {
            Some(id) => format!("OAuth (client {id})"),
            None => "OAuth".to_string(),
        }
    } else {
        "its key".to_string()
    };
    format!(
        "{}  {} ({}) — {state}\n  reads: {}\n  signs in with: {sign_in}\n  Ask: {}{} · proposes \
         memories: {} · last used: {}",
        s(c, "id"),
        s(c, "name"),
        s(c, "client_label"),
        reach_words(c),
        if c["ask"] == json!(true) { "on" } else { "off" },
        c["asks_per_day"]
            .as_u64()
            .map(|n| format!(" ({n} a day)"))
            .unwrap_or_default(),
        if c["may_propose"] == json!(true) {
            "yes, for your review"
        } else {
            "no"
        },
        c["last_used_at"]
            .as_str()
            .map(|t| t.get(..16).unwrap_or(t).replace('T', " "))
            .unwrap_or_else(|| "never".into()),
    )
}

fn print_setup(setup: &Value) {
    println!("\nHow to connect {}:", s(setup, "label"));
    for step in setup["steps"].as_array().into_iter().flatten() {
        println!("  - {}", step.as_str().unwrap_or(""));
    }
    if let Some(snippet) = setup["snippet"].as_str() {
        println!();
        for l in snippet.lines() {
            println!("    {l}");
        }
    }
    if let Some(note) = setup["note"].as_str() {
        println!("\n  {note}");
    }
}

/// The answer that carries a key, printed: the key once, the URL, the steps.
fn print_made(made: &Value) {
    let c = &made["connection"];
    println!("{}", line(c));
    println!("\nMCP URL: {}", s(made, "mcp_url"));
    match made["key"]["secret"].as_str() {
        Some(secret) => {
            println!("\nIts key (shown ONCE — Hearthloom keeps only a hash):\n\n  {secret}\n");
            println!(
                "Keep it in an environment variable or the app's secret store, never in a \
                 shared file."
            );
        }
        None if made["oauth"].is_object() => {
            let oauth = &made["oauth"];
            println!("\nIts OAuth client (the app signs in with it; it never sees a key):");
            println!("\n  client ID:     {}", s(oauth, "client_id"));
            match oauth["client_secret"].as_str() {
                Some(secret) => println!(
                    "  client secret: {secret}\n\n(the secret is shown ONCE — Hearthloom keeps \
                     only a hash)"
                ),
                None => println!(
                    "\nThe client secret is the one you were shown when it was made; the app signs \
                     in again with it (`connections key <name> --new-client` for a new one)."
                ),
            }
        }
        None => {
            if let Some(note) = made["note"].as_str() {
                println!("\n{note}");
            }
        }
    }
    print_setup(&made["setup"]);
}

pub async fn run(client: &Client, op: Op, as_json: bool) -> Result<()> {
    match op {
        Op::List => {
            let view = client.get("/v1/agents/connections", &[]).await?;
            if as_json {
                println!("{view}");
                return Ok(());
            }
            let rows = view["connections"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                println!(
                    "no connected apps yet — hearthloom connections add <name> --client \
                     chatgpt|claude|claude_code|codex|other --reach everything_but_health"
                );
            }
            for c in &rows {
                println!("{}\n", line(c));
            }
            println!("MCP URL: {}", s(&view, "mcp_url"));
        }
        Op::Show(agent) => {
            let view = client
                .get(&format!("/v1/agents/connections/{}", segment(&agent)), &[])
                .await?;
            if as_json {
                println!("{view}");
                return Ok(());
            }
            println!("{}", line(&view));
            if !s(&view, "role").is_empty() {
                println!("  role: {}", s(&view, "role"));
            }
            println!("\nMCP URL: {}", s(&view, "mcp_url"));
            print_setup(&view["setup"]);
        }
        Op::Add(spec) => {
            let made = client
                .post(
                    "/v1/agents/connections",
                    &json!({
                        "name": spec.name, "client": spec.client, "role": spec.role,
                        "reach": spec.reach, "compartments": spec.compartments,
                        "ask": spec.ask, "asks_per_day": spec.asks_per_day,
                        "may_propose": spec.may_propose, "sign_in": spec.sign_in,
                        "redirect_uri": spec.redirect_uri,
                    }),
                )
                .await?;
            if as_json {
                println!("{made}");
            } else {
                print_made(&made);
            }
        }
        Op::Key {
            agent,
            ask,
            asks_per_day,
            may_propose,
            new_client,
        } => {
            let made = client
                .post(
                    &format!("/v1/agents/connections/{}/key", segment(&agent)),
                    &json!({"ask": ask, "asks_per_day": asks_per_day, "may_propose": may_propose,
                            "new_client": new_client}),
                )
                .await?;
            if as_json {
                println!("{made}");
            } else {
                if made["oauth"].is_object() {
                    println!(
                        "A new key; its sign-in ended, so the app asks you to sign in again.\n"
                    );
                } else {
                    println!("A new key; the old one no longer works.\n");
                }
                print_made(&made);
            }
        }
        Op::Revoke { agent, yes } => {
            if !yes {
                bail!(
                    "revoking {agent} takes its key away and stops it at once (its history \
                     stays; `hearthloom agents start` and `connections key` bring it back). \
                     Run again with --yes to revoke it."
                );
            }
            let out = client
                .post(
                    &format!("/v1/agents/connections/{}/revoke", segment(&agent)),
                    &json!({}),
                )
                .await?;
            if as_json {
                println!("{out}");
            } else {
                let plural = |n: u64| if n == 1 { "" } else { "s" };
                let keys = out["keys_revoked"].as_u64().unwrap_or(0);
                let clients = out["oauth_clients_revoked"].as_u64().unwrap_or(0);
                println!(
                    "revoked {} ({keys} key{} and {clients} OAuth client{} revoked; stopped)",
                    s(&out["connection"], "name"),
                    plural(keys),
                    plural(clients),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_name_is_one_path_segment() {
        assert_eq!(segment("ag_1a2b"), "ag_1a2b");
        assert_eq!(segment("my chat/app"), "my%20chat%2Fapp");
    }

    #[test]
    fn test_a_line_never_shows_a_secret_and_says_its_state() {
        let c = json!({"id": "ag_1", "name": "helper", "client_label": "Claude", "reach": "all",
                       "ask": false, "may_propose": true, "revoked": false, "stopped": true});
        let l = line(&c);
        assert!(
            l.contains("STOPPED") && l.contains("all memories but the vault"),
            "{l}"
        );
        assert!(l.contains("never"));
    }
}
