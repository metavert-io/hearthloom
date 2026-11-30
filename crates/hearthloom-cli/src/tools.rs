//! Tool servers and skills for agents' runs from the command line (0.5.102):
//! `hearthloom agents tools [list|add|remove|grant|revoke]` and `hearthloom
//! agents skills grant|revoke`. Everything goes through the node's owner
//! routes (daemon agents/tools.rs); changes need the vault open.

use anyhow::Result;
use serde_json::{json, Value};

use crate::client::Client;

pub async fn list(client: &Client, as_json: bool) -> Result<()> {
    let res = client.get("/v1/agents/tools", &[]).await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let servers = res["servers"].as_array().cloned().unwrap_or_default();
    if servers.is_empty() {
        println!(
            "no tool servers yet — `hearthloom agents tools add <name> --command /path/to/server`"
        );
    }
    for s in &servers {
        let server = &s["server"];
        println!(
            "· {} — {} {}",
            server["name"].as_str().unwrap_or("?"),
            server["command"].as_str().unwrap_or("?"),
            server["args"]
                .as_array()
                .map(|a| a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" "))
                .unwrap_or_default()
        );
        println!(
            "    its calls count as: {}{}",
            s["decided_as"]
                .as_array()
                .map(|a| a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default(),
            if s["sandboxed"].as_bool() == Some(true) {
                " · inside the sandbox"
            } else {
                " · OUTSIDE any sandbox: it runs as your account does"
            }
        );
    }
    for a in res["agents"].as_array().into_iter().flatten() {
        let tools: Vec<&str> = a["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["server"].as_str())
            .collect();
        let skills: Vec<&str> = a["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str())
            .collect();
        if !tools.is_empty() || !skills.is_empty() {
            println!(
                "{}: tools {} · skills {}",
                a["name"].as_str().unwrap_or("?"),
                if tools.is_empty() {
                    "none".to_string()
                } else {
                    tools.join(", ")
                },
                if skills.is_empty() {
                    "none".to_string()
                } else {
                    skills.join(", ")
                }
            );
        }
    }
    Ok(())
}

async fn servers(client: &Client) -> Result<Vec<Value>> {
    let res = client.get("/v1/agents/tools", &[]).await?;
    Ok(res["servers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s["server"].clone())
        .collect())
}

pub async fn add(client: &Client, server: Value, as_json: bool) -> Result<()> {
    let mut all = servers(client).await?;
    all.retain(|s| s["name"] != server["name"]);
    all.push(server.clone());
    let res = client
        .post("/v1/agents/tools", &json!({"servers": all}))
        .await?;
    if as_json {
        println!("{res}");
    } else {
        println!(
            "✓ registered {} — grant it to an agent with `hearthloom agents tools grant <agent> {}`",
            server["name"].as_str().unwrap_or("?"),
            server["name"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}

pub async fn remove(client: &Client, name: &str, as_json: bool) -> Result<()> {
    let mut all = servers(client).await?;
    let before = all.len();
    all.retain(|s| s["name"] != name);
    if all.len() == before {
        anyhow::bail!("no tool server {name:?}");
    }
    let res = client
        .post("/v1/agents/tools", &json!({"servers": all}))
        .await?;
    if as_json {
        println!("{res}");
    } else {
        println!("✓ removed {name} — an agent granted it is offered nothing of it now");
    }
    Ok(())
}

pub async fn grant(
    client: &Client,
    agent: &str,
    server: &str,
    give: bool,
    as_json: bool,
) -> Result<()> {
    let res = client
        .post(
            "/v1/agents/tools/grant",
            &json!({"agent": agent, "server": server, "grant": give}),
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    if !give {
        println!("✓ {server} taken back from {agent}");
        return Ok(());
    }
    println!("✓ granted {server} to {agent}, with these tools as they are now:");
    for t in res["tools"].as_array().into_iter().flatten() {
        println!(
            "  · {} — {}",
            t["name"].as_str().unwrap_or("?"),
            t["description"].as_str().unwrap_or("")
        );
        if let Some(schema) = t["input_schema"].as_str() {
            println!("      takes: {schema}");
        }
    }
    for t in res["left_out"].as_array().into_iter().flatten() {
        println!("  (left out, a name Hearthloom can't offer: {t})");
    }
    println!(
        "  each call is decided as: {}{}",
        res["decided_as"]
            .as_array()
            .map(|a| a
                .iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_default(),
        if res["sandboxed"].as_bool() == Some(true) {
            ""
        } else {
            " (it runs outside any sandbox)"
        }
    );
    Ok(())
}

pub async fn skill(
    client: &Client,
    agent: &str,
    skill: &str,
    give: bool,
    as_json: bool,
) -> Result<()> {
    let res = client
        .post(
            "/v1/agents/skills/grant",
            &json!({"agent": agent, "skill": skill, "grant": give}),
        )
        .await?;
    if as_json {
        println!("{res}");
    } else if give {
        println!(
            "✓ {agent}'s runs get {skill} while it's adopted for {agent} at its text — a run that \
             uses a publisher's skill asks before every action"
        );
    } else {
        println!("✓ {skill} taken back from {agent}");
    }
    Ok(())
}
