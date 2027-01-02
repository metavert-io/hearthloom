//! `hearthloom agents messages` and `agents communicates`: what your agents
//! told you, and how each is asked to (`/v1/agents/log`, `/v1/agents/comms`;
//! core store/agent_log.rs). Messages between agents are `inbox`.
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::client::Client;

#[derive(clap::Args, Debug, Default)]
pub struct Which {
    /// Only this agent's (name or id).
    pub agent: Option<String>,
    /// Only one moment: started, finished, didnt_finish, needs_you or note.
    #[arg(long)]
    pub moment: Option<String>,
    /// Only those about one run (at_…) or to-do.
    #[arg(long)]
    pub about: Option<String>,
    /// How many (at most 200).
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    /// Skip this many of the newest.
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
}

#[derive(clap::Args, Debug, Default)]
pub struct Comms {
    /// How much of a report a message keeps: short, normal or full.
    #[arg(long)]
    pub detail: Option<String>,
    /// The moments to tell you of, comma-separated: started, finished,
    /// didnt_finish, needs_you (or `none`).
    #[arg(long)]
    pub moments: Option<String>,
    /// An earlier note on style ("" clears it). `agents tell` is the way to
    /// tell it how to write.
    #[arg(long)]
    pub note: Option<String>,
}

impl Comms {
    /// The change to send; None when no flag was given.
    fn change(&self) -> Option<Value> {
        let mut out = Map::new();
        if let Some(detail) = &self.detail {
            out.insert("detail".into(), json!(detail));
        }
        if let Some(moments) = &self.moments {
            let named = if moments == "none" {
                Vec::new()
            } else {
                crate::clearance::list(moments)
            };
            out.insert("moments".into(), json!(named));
        }
        if let Some(note) = &self.note {
            out.insert("note".into(), json!(note));
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// One message as the terminal shows it.
fn lines(m: &Value) -> String {
    let at = s(m, "at");
    let mut out = format!(
        "{}  {}  {}{}",
        at.get(..16).unwrap_or(at).replace('T', " "),
        s(&m["agent"], "name"),
        s(m, "label"),
        if s(m, "about").is_empty() {
            String::new()
        } else {
            format!(": {}", s(m, "about"))
        }
    );
    for line in s(m, "text").lines().filter(|l| !l.trim().is_empty()) {
        out.push_str(&format!("\n    {line}"));
    }
    for (key, what, command) in [
        ("report", "report", "show"),
        ("message", "message", "inbox read"),
    ] {
        if let Some(id) = m[key].as_str() {
            out.push_str(&format!(
                "\n    the whole {what}: hearthloom {command} {id}"
            ));
        }
    }
    if !s(m, "only_open").is_empty() {
        out.push_str(&format!("\n    [{}]", s(m, "only_open")));
    }
    // that it is kept here goes without saying
    for went in m["delivery"].as_array().into_iter().flatten() {
        if !s(went, "label").is_empty() {
            let why = s(went, "why");
            let why = if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            };
            out.push_str(&format!("\n    [{}{why}]", s(went, "label")));
        }
    }
    out
}

pub async fn list(client: &Client, which: &Which, as_json: bool) -> Result<()> {
    if !(1..=200).contains(&which.limit) {
        bail!("--limit is 1 to 200");
    }
    let mut query = vec![
        ("limit", which.limit.to_string()),
        ("offset", which.offset.to_string()),
    ];
    for (key, value) in [
        ("agent", &which.agent),
        ("moment", &which.moment),
        ("about", &which.about),
    ] {
        if let Some(value) = value {
            query.push((key, value.clone()));
        }
    }
    let page = client.get("/v1/agents/log", &query).await?;
    if as_json {
        println!("{page}");
        return Ok(());
    }
    let messages = page["messages"].as_array().cloned().unwrap_or_default();
    if messages.is_empty() {
        println!("no messages (they are kept {} days)", page["keep_days"]);
    }
    for m in &messages {
        println!("{}", lines(m));
    }
    if let Some(next) = page["next_offset"].as_u64() {
        println!("\nearlier ones: --offset {next}");
    } else if page["stopped"] == true {
        println!("\nolder ones weren't looked through: name an agent, or unlock the vault");
    }
    Ok(())
}

pub async fn comms(client: &Client, agent: &str, flags: &Comms, as_json: bool) -> Result<()> {
    let view = match flags.change() {
        Some(change) => {
            client
                .post("/v1/agents/comms", &json!({"id": agent, "comms": change}))
                .await?
        }
        None => {
            client
                .get("/v1/agents/comms", &[("id", agent.to_string())])
                .await?
        }
    };
    if as_json {
        println!("{view}");
        return Ok(());
    }
    let c = &view["comms"];
    let moments: Vec<&str> = c["moments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str())
        .collect();
    println!("{}", s(&view["agent"], "name"));
    println!("  detail   {}", s(c, "detail"));
    println!(
        "  moments  {}",
        if moments.is_empty() {
            "none".into()
        } else {
            moments.join(", ")
        }
    );
    println!(
        "  note     {}",
        if s(c, "note").is_empty() {
            "-"
        } else {
            s(c, "note")
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_only_what_was_given_is_sent() {
        assert_eq!(Comms::default().change(), None);
        let some = Comms {
            moments: Some("finished,needs_you".into()),
            note: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(
            some.change().unwrap(),
            json!({"moments": ["finished", "needs_you"], "note": ""})
        );
        let none = Comms {
            moments: Some("none".into()),
            ..Default::default()
        };
        assert_eq!(none.change().unwrap(), json!({"moments": []}));
    }

    #[test]
    fn test_a_message_reads_as_a_line_and_its_text() {
        let m = json!({"at": "2026-05-01T08:12:00Z", "agent": {"name": "Scout"},
            "label": "Finished", "about": "count the boats", "text": "Twelve.\n\nTwo moored.",
            "delivery": [{"channel": "hearthloom", "state": "kept"},
                {"channel": "chat", "state": "failed", "label": "Not sent to Chat", "why": "too long"}]});
        assert_eq!(
            lines(&m),
            "2026-05-01 08:12  Scout  Finished: count the boats\n    Twelve.\n    Two moored.\n    \
             [Not sent to Chat: too long]"
        );
    }
    /// What it says to type is a command there is.
    #[test]
    fn test_a_cut_message_names_the_command_that_prints_it_whole() {
        use clap::Parser;
        for (key, id) in [("report", "ep_1"), ("message", "am_1")] {
            let out = lines(&json!({ key: id }));
            let command = out.split(": ").last().unwrap();
            assert!(command.ends_with(id), "{out}");
            assert!(
                crate::Cli::try_parse_from(command.split(' ')).is_ok(),
                "{command}"
            );
        }
    }
}
