//! `hearthloom agents sees|preview` and `connections sees|preview`: what an
//! agent or a connected app can see beside its memories — notes, tasks and
//! goals, agents and their jobs, sources read in place, AI usage — each
//! with a switch (`/v1/agents/sees`, core store/sees.rs). A kind added
//! after an agent was made is off until you turn it on. Changing it and the
//! preview need the vault unlocked; the vault itself is never in it. Which
//! memories it reads is `agents clearance`.
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::client::Client;

#[derive(clap::Args, Debug, Default)]
pub struct Switches {
    /// Turn these on, comma-separated: notes, tasks, agents (or
    /// agents:status), origin, usage — or `everything`.
    #[arg(long)]
    pub on: Option<String>,
    /// Turn these off, comma-separated (or `everything`).
    #[arg(long)]
    pub off: Option<String>,
}

const KINDS: &[&str] = &["notes", "tasks", "agents", "origin", "usage"];

impl Switches {
    /// The change to send (kind → level); None when no flag was given.
    pub fn change(&self) -> Result<Option<Value>> {
        let mut out = Map::new();
        for (raw, level) in [(&self.on, "on"), (&self.off, "off")] {
            for item in raw
                .as_deref()
                .map(crate::clearance::list)
                .unwrap_or_default()
            {
                if item == "everything" {
                    for kind in KINDS {
                        out.insert(kind.to_string(), json!(level));
                    }
                    continue;
                }
                let (kind, at) = match item.split_once(':') {
                    Some((kind, at)) if level == "on" => (kind, at),
                    Some(_) => bail!("--off takes only the kind's name (not {item:?})"),
                    None => (item.as_str(), level),
                };
                out.insert(kind.to_string(), json!(at));
            }
        }
        Ok((!out.is_empty()).then_some(Value::Object(out)))
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// A name as it is typed in a command: one with spaces in quotes.
fn shell_word(name: &str) -> String {
    if name
        .chars()
        .all(|c| c.is_alphanumeric() || "_-.".contains(c))
    {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "'\\''"))
    }
}

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// The lines under an agent: its label, what was never decided, and what it
/// asked for while off.
pub fn lines(sees: &Value, id: &str) -> String {
    let mut out = format!("can see: {}", s(sees, "label"));
    let ask: Vec<&str> = rows(&sees["undecided"]).map(|k| s(k, "name")).collect();
    if !ask.is_empty() {
        let ids: Vec<&str> = rows(&sees["undecided"]).map(|k| s(k, "id")).collect();
        out.push_str(&format!(
            "\n  can't see: {} — turn on: hearthloom agents sees {} --on {}",
            ask.join(", "),
            shell_word(id),
            ids.join(",")
        ));
    }
    let refused: Vec<String> = rows(&sees["refused"])
        .map(|r| format!("{} ({} times)", s(r, "name"), r["count"]))
        .collect();
    if !refused.is_empty() {
        out.push_str(&format!("\n  asked for, but off: {}", refused.join(", ")));
    }
    out
}

fn query(raw: &str) -> [(&'static str, String); 1] {
    [("id", raw.to_string())]
}

pub async fn run(client: &Client, agent: &str, flags: &Switches, as_json: bool) -> Result<()> {
    let view = match flags.change()? {
        Some(change) => {
            client
                .post("/v1/agents/sees", &json!({"id": agent, "sees": change}))
                .await?
        }
        None => client.get("/v1/agents/sees", &query(agent)).await?,
    };
    if as_json {
        println!("{view}");
        return Ok(());
    }
    let sees = &view["sees"];
    println!("{} {}", s(&view["agent"], "name"), lines(sees, agent));
    for k in rows(&sees["kinds"]) {
        println!(
            "  {:<9} {:<8} {}{}",
            s(k, "id"),
            s(k, "level"),
            s(k, "what"),
            k["why"]
                .as_str()
                .map(|w| format!(" (shows nothing: {w})"))
                .unwrap_or_default()
        );
    }
    println!(
        "\nmemories and health: hearthloom agents clearance {}",
        shell_word(agent)
    );
    Ok(())
}

pub async fn preview(client: &Client, agent: &str, as_json: bool) -> Result<()> {
    let view = client.get("/v1/agents/sees/preview", &query(agent)).await?;
    if as_json {
        println!("{view}");
        return Ok(());
    }
    println!(
        "{}: {}",
        s(&view["agent"], "name"),
        s(&view["sees"], "label")
    );
    if let Some(why) = view["preview"]["refused"].as_str() {
        println!("  nothing now: {why}");
    }
    for k in rows(&view["preview"]["kinds"]) {
        println!("\n{}", s(k, "name"));
        let mut any = false;
        for i in rows(&k["items"]) {
            any = true;
            let at = s(i, "at");
            println!(
                "  {}  {}",
                at.get(..10).unwrap_or("          "),
                s(i, "title")
            );
        }
        if !any {
            println!(
                "  {}",
                if s(k, "level") == "off" {
                    s(k, "note")
                } else {
                    "nothing there now"
                }
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_name_with_spaces_is_quoted() {
        assert_eq!(shell_word("Scout"), "Scout");
        assert_eq!(shell_word("Chat app"), "'Chat app'");
        assert_eq!(shell_word("Ann's $x"), "'Ann'\\''s $x'");
    }

    #[test]
    fn test_flags_make_one_change() {
        let flags = |on: Option<&str>, off: Option<&str>| Switches {
            on: on.map(String::from),
            off: off.map(String::from),
        };
        assert_eq!(flags(None, None).change().unwrap(), None);
        assert_eq!(
            flags(Some("notes,agents:status"), Some("usage"))
                .change()
                .unwrap(),
            Some(json!({"notes": "on", "agents": "status", "usage": "off"}))
        );
        // everything but one
        let most = flags(Some("everything"), Some("notes"))
            .change()
            .unwrap()
            .unwrap();
        assert_eq!(most["notes"], "off");
        assert_eq!(most["origin"], "on");
        assert!(flags(None, Some("agents:status")).change().is_err());
        // the kinds are the table's
        let table: Vec<&str> = hearthloom_core::store::switched_kinds()
            .map(|k| k.id)
            .collect();
        assert_eq!(KINDS, table);
    }

    #[test]
    fn test_the_lines_ask_once_and_name_what_was_refused() {
        let sees = json!({"label": "Everything but the vault, except notes",
            "undecided": [{"id": "notes", "name": "notes"}],
            "refused": [{"kind": "notes", "name": "notes", "count": 2, "at": "2026-05-01"}]});
        let said = lines(&sees, "ag_1");
        assert!(said.contains("except notes"), "{said}");
        assert!(said.contains("agents sees ag_1 --on notes"), "{said}");
        assert!(
            said.contains("asked for, but off: notes (2 times)"),
            "{said}"
        );
    }
}
