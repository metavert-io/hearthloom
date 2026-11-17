//! `hearthloom inbox | send | board` (v79): coordination from the owner's
//! side, through the HTTP API (the agents themselves use MCP's `inbox`,
//! `send` and `board` tools — the same operations). Agents never talk to
//! each other directly: every message and board entry passes Hearthloom,
//! which names the writer, keeps the record, holds what your agent settings
//! say to ask about, and refuses what the reader isn't cleared for. Who an
//! agent may message is its talk list (`hearthloom agents clearance <agent>
//! --talk <agent>,owner`, vault unlocked).
use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::client::Client;

pub enum Op {
    Inbox {
        agent: Option<String>,
        held: bool,
    },
    Read(String),
    Ack(String),
    Decide {
        id: String,
        send: bool,
    },
    Send {
        to: String,
        text: String,
        thread: Option<String>,
        settles: bool,
    },
    Boards,
    BoardShow(String),
    BoardNew {
        name: String,
        compartment: String,
        title: Option<String>,
        scope: Option<String>,
        text: Option<String>,
    },
    BoardAdd {
        name: String,
        text: String,
        section: Option<String>,
    },
    BoardDecide {
        entry: String,
        action: String,
    },
    BoardTrim {
        name: String,
        before: Option<String>,
    },
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn when(v: &Value, key: &str) -> String {
    let t = s(v, key);
    t.get(..16).unwrap_or(t).replace('T', " ")
}

fn message_line(m: &Value) -> String {
    let status = match s(m, "status") {
        "sent" if m["read_at"].is_null() && s(m, "recipient") == "owner" => "new".to_string(),
        "sent" => String::new(),
        other => format!("[{other}] "),
    };
    format!(
        "{}  {}  {} → {}  {}{}",
        s(m, "id"),
        when(m, "sent_at"),
        s(m, "sender_name"),
        s(m, "recipient_name"),
        if status == "new" {
            "● ".to_string()
        } else {
            status
        },
        s(m, "body").lines().next().unwrap_or("")
    )
}

fn entry_line(e: &Value) -> String {
    let who = if e["owners"] == json!(true) {
        "you".to_string()
    } else {
        s(e, "writer_name").to_string()
    };
    let what = match s(e, "kind") {
        "section" => format!(" (section {})", s(e, "section")),
        "proposal" => format!(
            " (proposed post for {}: {})",
            s(e, "target"),
            e["outcome"].as_str().unwrap_or("waiting for you")
        ),
        _ => String::new(),
    };
    let status = match s(e, "status") {
        "live" => String::new(),
        other => format!(" [{other}]"),
    };
    format!(
        "{}  {}  {who}{what}{status}: {}",
        s(e, "id"),
        when(e, "created_at"),
        s(e, "body")
    )
}

pub async fn run(client: &Client, op: Op, as_json: bool) -> Result<()> {
    match op {
        Op::Inbox { agent, held } => {
            let mut query = vec![("held", held.to_string())];
            if let Some(agent) = agent {
                query.push(("agent", agent));
            }
            let res = client.get("/v1/agents/messages", &query).await?;
            if as_json {
                println!("{res}");
                return Ok(());
            }
            let messages = res["messages"].as_array().cloned().unwrap_or_default();
            if messages.is_empty() {
                println!(
                    "no messages{} — agents message each other and you through Hearthloom, \
                     only whom their talk list names",
                    if held { " waiting for your OK" } else { "" }
                );
            }
            for m in &messages {
                println!("{}", message_line(m));
            }
            if res["unread"].as_u64().unwrap_or(0) > 0 {
                println!(
                    "\n{} new to you — hearthloom inbox read <id>",
                    res["unread"]
                );
            }
        }
        Op::Read(id) => {
            let res = client
                .get(&format!("/v1/agents/messages/{id}"), &[])
                .await?;
            if res["message"]["recipient"] == json!("owner") && res["message"]["read_at"].is_null()
            {
                client
                    .post(
                        &format!("/v1/agents/messages/{id}"),
                        &json!({"action": "read"}),
                    )
                    .await?;
            }
            if as_json {
                println!("{res}");
                return Ok(());
            }
            for m in res["thread"].as_array().into_iter().flatten() {
                println!(
                    "{}  {} → {}  ({}{})\n{}\n",
                    when(m, "sent_at"),
                    s(m, "sender_name"),
                    s(m, "recipient_name"),
                    s(m, "status"),
                    m["reason"]
                        .as_str()
                        .map(|r| format!(": {r}"))
                        .unwrap_or_default(),
                    s(m, "body")
                );
            }
        }
        Op::Ack(id) => {
            let res = client
                .post(
                    &format!("/v1/agents/messages/{id}"),
                    &json!({"action": "ack"}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!("✓ acknowledged {id}");
            }
        }
        Op::Decide { id, send } => {
            let res = client
                .post(
                    &format!("/v1/agents/messages/{id}"),
                    &json!({"action": if send { "send" } else { "refuse" }}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                let m = &res["message"];
                match s(m, "status") {
                    "sent" => println!("✓ sent on to {}", s(m, "recipient_name")),
                    _ => println!(
                        "refused{}",
                        m["reason"]
                            .as_str()
                            .map(|r| format!(": {r}"))
                            .unwrap_or_default()
                    ),
                }
            }
        }
        Op::Send {
            to,
            text,
            thread,
            settles,
        } => {
            if text.trim().is_empty() {
                bail!("say what to send: hearthloom send <agent> <text…>");
            }
            let res = client
                .post(
                    "/v1/agents/messages",
                    &json!({"to": to, "text": text, "thread": thread, "settles": settles}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                let m = &res["message"];
                println!(
                    "✓ sent to {} ({}, thread {})",
                    s(m, "recipient_name"),
                    s(m, "id"),
                    s(m, "thread")
                );
            }
        }
        Op::Boards => {
            let res = client.get("/v1/boards", &[]).await?;
            if as_json {
                println!("{res}");
                return Ok(());
            }
            let boards = res["boards"].as_array().cloned().unwrap_or_default();
            if boards.is_empty() {
                println!(
                    "no boards — make one: hearthloom board new release-board --compartment area:work"
                );
            }
            for b in &boards {
                let board = &b["board"];
                println!(
                    "{}  {} ({}, {})  {} entries{}{}",
                    s(board, "name"),
                    s(board, "title"),
                    s(board, "compartment"),
                    s(board, "status"),
                    b["entries"],
                    match b["held"].as_u64().unwrap_or(0) {
                        0 => String::new(),
                        n => format!(", {n} waiting for your OK"),
                    },
                    match b["proposals"].as_u64().unwrap_or(0) {
                        0 => String::new(),
                        n => format!(", {n} proposed post(s)"),
                    },
                );
            }
        }
        Op::BoardShow(name) => {
            let res = client.get(&format!("/v1/boards/{name}"), &[]).await?;
            if as_json {
                println!("{res}");
                return Ok(());
            }
            let board = &res["board"];
            println!(
                "{} — {} ({})\n",
                s(board, "name"),
                s(board, "title"),
                s(board, "compartment")
            );
            let text = s(&res, "text");
            if !text.trim().is_empty() {
                println!("{text}\n");
            }
            for e in res["entries"].as_array().into_iter().flatten() {
                println!("{}", entry_line(e));
            }
            let readers: Vec<&str> = res["readers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["name"].as_str())
                .collect();
            println!(
                "\nagents that see it: {}",
                if readers.is_empty() {
                    "none (an agent needs the board in its clearance's boards, and to be cleared for its compartment)".to_string()
                } else {
                    readers.join(", ")
                }
            );
        }
        Op::BoardNew {
            name,
            compartment,
            title,
            scope,
            text,
        } => {
            let res = client
                .post(
                    "/v1/boards",
                    &json!({"name": name, "compartment": compartment,
                            "title": title.unwrap_or_default(), "scope": scope,
                            "text": text.unwrap_or_default()}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!(
                    "✓ board {} ({}) — agents see it once their clearance names it: \
                     hearthloom agents clearance <agent> --boards {}",
                    s(&res["board"], "name"),
                    s(&res["board"], "compartment"),
                    s(&res["board"], "name")
                );
            }
        }
        Op::BoardAdd {
            name,
            text,
            section,
        } => {
            if text.trim().is_empty() {
                bail!("say what to write: hearthloom board add <board> <text…>");
            }
            let res = client
                .post(
                    &format!("/v1/boards/{name}/entries"),
                    &json!({"text": text, "section": section}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!("✓ {}", entry_line(&res["entry"]));
            }
        }
        Op::BoardDecide { entry, action } => {
            if !["approve", "refuse", "posted", "dismissed"].contains(&action.as_str()) {
                bail!(
                    "say approve or refuse (a held entry), posted or dismissed (a proposed post)"
                );
            }
            let res = client
                .post(
                    &format!("/v1/board-entries/{entry}"),
                    &json!({"action": action}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!("✓ {}", entry_line(&res["entry"]));
            }
        }
        Op::BoardTrim { name, before } => {
            let res = client
                .post(
                    &format!("/v1/boards/{name}/trim"),
                    &json!({"before": before}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!(
                    "✓ trimmed {} entr{}{}",
                    res["trimmed"],
                    if res["trimmed"] == json!(1) {
                        "y"
                    } else {
                        "ies"
                    },
                    match res["summary"].as_str() {
                        Some(id) => format!(" — filed in your record as the agents' words ({id})"),
                        None => String::new(),
                    }
                );
            }
        }
    }
    Ok(())
}
