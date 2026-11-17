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
    BoardShow {
        name: String,
        /// the page of entries written before this one (its id)
        before: Option<String>,
    },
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

/// Does reading this message mark it read? Only one sent to you that you
/// haven't read: the node marks nothing else (a held message waits for your
/// OK, a refused one was never sent), and asking it to fails.
fn marks_read(m: &Value) -> bool {
    m["recipient"] == json!("owner") && m["status"] == json!("sent") && m["read_at"].is_null()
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

/// What `board show` says after a page of entries (the node sends the
/// newest page first): how many entries wait for your OK when not all are
/// on this page, and how to ask for the page before — nothing when there is
/// none.
fn earlier_lines(name: &str, res: &Value) -> Vec<String> {
    let Some(earlier) = res["earlier"].as_str() else {
        return Vec::new();
    };
    let held_here = res["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["status"] == json!("held"))
        .count() as u64;
    let held = res["counts"]["held"].as_u64().unwrap_or(0);
    let mut out = vec![String::new()];
    if held > held_here {
        out.push(format!(
            "{held} waiting for your OK on this board, not all on this page"
        ));
    }
    out.push(format!(
        "earlier entries: hearthloom board show {name} --before {earlier}"
    ));
    out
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
            // only a message SENT to you is marked read — a held one waits
            // for your OK and a refused one never went; either is shown all
            // the same, and a mark that fails never keeps it from you
            if marks_read(&res["message"]) {
                if let Err(e) = client
                    .post(
                        &format!("/v1/agents/messages/{id}"),
                        &json!({"action": "read"}),
                    )
                    .await
                {
                    eprintln!("(couldn't mark it read: {e:#})");
                }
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
        Op::BoardShow { name, before } => {
            let query: Vec<(&str, String)> = before.into_iter().map(|b| ("before", b)).collect();
            let res = client.get(&format!("/v1/boards/{name}"), &query).await?;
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
            for line in earlier_lines(&name, &res) {
                println!("{line}");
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Reading a message marks it read only when it was sent to you and
    /// is unread: a held or refused one is shown without asking the node to
    /// mark it (which it refuses, and the message was never printed).
    #[test]
    fn test_only_a_sent_message_is_marked_read() {
        let message = |status: &str, read_at: Value| json!({"id": "am_1", "recipient": "owner", "status": status, "read_at": read_at});
        assert!(marks_read(&message("sent", Value::Null)));
        assert!(!marks_read(&message("held", Value::Null)));
        assert!(!marks_read(&message("refused", Value::Null)));
        assert!(!marks_read(&message("sent", json!("2026-11-01T10:00:00Z"))));
        let mut to_agent = message("sent", Value::Null);
        to_agent["recipient"] = json!("ag_one");
        assert!(!marks_read(&to_agent));
    }

    /// A board shown a page at a time says how to ask for the page before,
    /// and when entries waiting for your OK aren't all on this page.
    #[test]
    fn test_a_board_page_says_how_to_reach_earlier_entries() {
        let page = json!({
            "entries": [{"id": "be_2", "status": "live"}],
            "earlier": "be_2",
            "counts": {"held": 1},
        });
        let lines = earlier_lines("launch", &page).join("\n");
        assert!(
            lines.contains("hearthloom board show launch --before be_2"),
            "{lines}"
        );
        assert!(lines.contains("1 waiting for your OK"), "{lines}");
        let last = json!({"entries": [{"id": "be_1", "status": "held"}], "earlier": null,
            "counts": {"held": 1}});
        assert!(earlier_lines("launch", &last).is_empty());
    }
}
