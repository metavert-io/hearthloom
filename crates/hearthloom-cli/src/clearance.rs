//! `hearthloom agents clearance`: what each agent may read of your record
//! (v74, core store/clearance.rs). `memory` is `all` (everything but the
//! vault), `compartments` (only the life areas, sources and Projects
//! named: `area:work`, `source:substack`, `project:<Project name>`) or `none` (no
//! key; tasks carry only your own words). `talk` and `boards` name the
//! agents it may message and the boards it may use (empty by default; a
//! later version uses them). Reading and changing it needs the owner and
//! the vault unlocked; nothing in the vault ever reaches an agent. A new
//! agent starts with `none` (v77) until the owner raises it here or on the
//! Agents page; the agents a node had when it upgraded keep what they had.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::client::Client;

/// Said with every listing, and when an agent reads none: where a new
/// agent starts, and how to raise it.
pub const STARTS_WITH_NONE: &str = "a new agent starts with no memory of your record (no key; \
     tasks Ask hands it carry only your own words) until you raise it:\n  \
     hearthloom agents clearance <agent> --memory all\n  \
     hearthloom agents clearance <agent> --compartments area:work,source:substack";

pub struct Change {
    pub memory: Option<String>,
    pub compartments: Option<Vec<String>>,
    pub talk: Option<Vec<String>>,
    pub boards: Option<Vec<String>>,
}

impl Change {
    fn is_empty(&self) -> bool {
        self.memory.is_none()
            && self.compartments.is_none()
            && self.talk.is_none()
            && self.boards.is_none()
    }
}

/// A comma-separated list (`--compartments area:work,source:substack`).
pub fn list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}

/// The clearance to send: the agent's current one with the flags laid
/// over it. Naming compartments implies `memory: compartments`; any other
/// level drops them.
pub fn merged(current: &Value, change: &Change) -> Value {
    let memory = change
        .memory
        .clone()
        .or_else(|| change.compartments.as_ref().map(|_| "compartments".into()))
        .unwrap_or_else(|| current["memory"].as_str().unwrap_or("none").to_string());
    let compartments = if memory == "compartments" {
        change
            .compartments
            .clone()
            .unwrap_or_else(|| strings(&current["compartments"]))
    } else {
        Vec::new()
    };
    json!({
        "memory": memory,
        "compartments": compartments,
        "talk": change.talk.clone().unwrap_or_else(|| strings(&current["talk"])),
        "boards": change.boards.clone().unwrap_or_else(|| strings(&current["boards"])),
    })
}

fn line(agent: &Value) -> String {
    let c = &agent["clearance"];
    let mut out = format!(
        "{}  {} ({} on {}) — {}{}",
        agent["id"].as_str().unwrap_or("?"),
        agent["name"].as_str().unwrap_or("?"),
        agent["harness"].as_str().unwrap_or("?"),
        agent["node"].as_str().unwrap_or("?"),
        c["says"].as_str().unwrap_or("?"),
        if c["set"] == json!(true) {
            ""
        } else {
            " (nothing chosen yet — where a new agent starts)"
        },
    );
    for (key, what) in [("talk", "may message"), ("boards", "boards")] {
        let items = strings(&c[key]);
        if !items.is_empty() {
            out.push_str(&format!("\n    {what}: {}", items.join(", ")));
        }
    }
    out
}

pub async fn run(
    client: &Client,
    agent: Option<String>,
    change: Change,
    as_json: bool,
) -> Result<()> {
    let view = client.get("/v1/agents/clearance", &[]).await?;
    let agents = view["agents"].as_array().cloned().unwrap_or_default();
    let Some(wanted) = agent else {
        if !change.is_empty() {
            bail!("say which agent: hearthloom agents clearance <agent> --memory …");
        }
        if as_json {
            println!("{view}");
            return Ok(());
        }
        if agents.is_empty() {
            println!("no agents yet — add one under ☰ → Agents");
        }
        for a in &agents {
            println!("{}", line(a));
        }
        println!("\n{STARTS_WITH_NONE}");
        println!(
            "nothing in the vault ever reaches an agent. Compartments: area:<{}>, \
             source:<name>, project:<Project name>",
            view["choices"]["areas"]
                .as_array()
                .map(|a| a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join("|"))
                .unwrap_or_default()
        );
        return Ok(());
    };
    let found: Vec<&Value> = agents
        .iter()
        .filter(|a| {
            a["id"].as_str() == Some(wanted.as_str())
                || a["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&wanted))
        })
        .collect();
    let agent = match found.as_slice() {
        [one] => *one,
        [] => bail!("no agent {wanted:?} (see: hearthloom agents clearance)"),
        _ => bail!("more than one agent is called {wanted:?} — give its id"),
    };
    if change.is_empty() {
        if as_json {
            println!("{agent}");
        } else {
            println!("{}", line(agent));
            if agent["clearance"]["memory"] == json!("none") {
                println!("\n{STARTS_WITH_NONE}");
            }
        }
        return Ok(());
    }
    let clearance = merged(&agent["clearance"], &change);
    let res = client
        .post(
            "/v1/agents/clearance",
            &json!({"id": agent["id"], "clearance": clearance}),
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    println!(
        "✓ {} {}",
        res["agent"]["name"].as_str().unwrap_or("?"),
        res["clearance"]["says"].as_str().unwrap_or("?")
    );
    if res["stored"]["memory"] == json!("none") {
        println!("  it holds no key now; tasks Ask hands it carry only your own words");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_flags_lay_over_the_current_clearance() {
        let current = json!({"memory": "compartments", "compartments": ["area:work"],
                             "talk": ["ag_a"], "boards": []});
        let none = Change {
            memory: Some("none".into()),
            compartments: None,
            talk: None,
            boards: None,
        };
        let out = merged(&current, &none);
        assert_eq!(out["memory"], "none");
        assert_eq!(out["compartments"], json!([]));
        assert_eq!(out["talk"], json!(["ag_a"]), "untouched lists stay");
        let more = Change {
            memory: None,
            compartments: Some(list("area:work, source:substack")),
            talk: None,
            boards: Some(list("launch")),
        };
        let out = merged(&json!({"memory": "all"}), &more);
        assert_eq!(
            out["memory"], "compartments",
            "naming compartments implies them"
        );
        assert_eq!(out["compartments"], json!(["area:work", "source:substack"]));
        assert_eq!(out["boards"], json!(["launch"]));
    }

    /// A change that names no level keeps the agent's; one whose level the
    /// view doesn't say is none — where a new agent starts — never all.
    #[test]
    fn test_a_change_never_raises_an_unknown_level_to_all() {
        let talk_only = Change {
            memory: None,
            compartments: None,
            talk: Some(list("ag_b")),
            boards: None,
        };
        assert_eq!(merged(&json!({}), &talk_only)["memory"], "none");
        assert_eq!(
            merged(&json!({"memory": "all"}), &talk_only)["memory"],
            "all"
        );
        assert!(STARTS_WITH_NONE.contains("--memory all"));
    }
}
