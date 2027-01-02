//! `hearthloom agents charter|envelope|secret|chain` (v75).
//!
//! - charter: what an agent is for (role, strengths), its monthly budget
//!   (alerts at 80% and 100%; "pause new tasks" off by default), the
//!   commands that count as reading for a coding agent (Claude Code, Codex,
//!   Antigravity), and whether
//!   Ask may use it. Synced to every node.
//! - envelope: a coding agent's environment on this node — network
//!   (none | allowlist | open), the further paths it may write, the run
//!   secrets that reach it, and whether Claude Code's sandbox is on (Codex's
//!   and Antigravity's always are).
//! - secret: the run secrets this node holds (names only ever shown; a
//!   value is read from stdin, prompted without echo, never argv).
//! - chain: one fetch task under the fetch envelope, then one acting task
//!   told its output as quoted data.
//!
//! All of it needs the owner, and all but `chain` the vault unlocked.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::client::Client;

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}

/// `on`/`off` (also yes/no, true/false).
pub fn switch(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" => Ok(true),
        "off" | "no" | "false" => Ok(false),
        other => bail!("say on or off (not {other:?})"),
    }
}

/// The agent the user named, from a list of `{id, name}`.
fn pick<'a>(agents: &'a [Value], wanted: &str, list_cmd: &str) -> Result<&'a Value> {
    let found: Vec<&Value> = agents
        .iter()
        .filter(|a| {
            a["id"].as_str() == Some(wanted)
                || a["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => bail!("no agent {wanted:?} (see: {list_cmd})"),
        _ => bail!("more than one agent is called {wanted:?} — give its id"),
    }
}

/* ————— charter ————— */

#[derive(Default)]
pub struct CharterChange {
    pub role: Option<String>,
    pub strengths: Option<Vec<String>>,
    /// Some(None) = no budget
    pub budget: Option<Option<f64>>,
    pub pause_at_budget: Option<bool>,
    pub read_commands: Option<Vec<String>>,
    pub ask: Option<bool>,
}

impl CharterChange {
    /// Only what the flags name (the server keeps the rest).
    pub fn body(&self) -> Value {
        let mut out = serde_json::Map::new();
        if let Some(role) = &self.role {
            out.insert("role".into(), json!(role));
        }
        if let Some(s) = &self.strengths {
            out.insert("strengths".into(), json!(s));
        }
        if let Some(b) = &self.budget {
            out.insert("budget_usd".into(), json!(b));
        }
        if let Some(p) = self.pause_at_budget {
            out.insert("pause_at_budget".into(), json!(p));
        }
        if let Some(r) = &self.read_commands {
            out.insert("read_commands".into(), json!(r));
        }
        if let Some(a) = self.ask {
            out.insert("ask_may_use".into(), json!(a));
        }
        Value::Object(out)
    }
}

/// `--budget 25` or `--budget none`.
pub fn budget(raw: &str) -> Result<Option<f64>> {
    match raw.trim().trim_start_matches('$') {
        "none" | "off" | "" => Ok(None),
        n => n
            .parse::<f64>()
            .ok()
            .filter(|b| b.is_finite() && *b > 0.0)
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("a budget is dollars a month (like 25), or none")),
    }
}

fn charter_lines(agent: &Value) -> String {
    let c = &agent["charter"];
    let mut out = format!(
        "{}  {} ({} on {}) — Ask {}",
        agent["id"].as_str().unwrap_or("?"),
        agent["name"].as_str().unwrap_or("?"),
        agent["harness"].as_str().unwrap_or("?"),
        agent["node"].as_str().unwrap_or("?"),
        if c["ask_may_use"] == json!(true) {
            "may use it"
        } else {
            "may not use it"
        },
    );
    if let Some(role) = c["role"].as_str().filter(|r| !r.is_empty()) {
        out.push_str(&format!("\n    role: {role}"));
    }
    let strengths = strings(&c["strengths"]);
    if !strengths.is_empty() {
        out.push_str(&format!("\n    good at: {}", strengths.join("; ")));
    }
    if let Some(b) = c["budget_usd"].as_f64() {
        out.push_str(&format!(
            "\n    budget: ${b:.2} a month{}{}",
            c["spent_usd"]
                .as_f64()
                .map(|s| match c["spent_subscription_usd"].as_f64() {
                    // subscription runs count at their API-equivalent cost
                    Some(sub) if sub > 0.0 =>
                        format!(" (${s:.2} so far, of which ${sub:.2} estimated (subscription))"),
                    _ => format!(" (${s:.2} so far)"),
                })
                .unwrap_or_default(),
            if c["pause_at_budget"] == json!(true) {
                ", new tasks pause at 100%"
            } else {
                ""
            }
        ));
    }
    let reads = strings(&c["read_commands"]);
    if !reads.is_empty() {
        out.push_str(&format!("\n    reading commands: {}", reads.join(", ")));
    }
    out
}

pub async fn charter(
    client: &Client,
    agent: Option<String>,
    change: CharterChange,
    as_json: bool,
) -> Result<()> {
    let view = client.get("/v1/agents/charter", &[]).await?;
    let agents = view["agents"].as_array().cloned().unwrap_or_default();
    let body = change.body();
    let changing = body.as_object().is_some_and(|m| !m.is_empty());
    let Some(wanted) = agent else {
        if changing {
            bail!("say which agent: hearthloom agents charter <agent> --role …");
        }
        if as_json {
            println!("{view}");
        } else if agents.is_empty() {
            println!("no agents yet — add one under ☰ → Agents");
        } else {
            for a in &agents {
                println!("{}", charter_lines(a));
            }
        }
        return Ok(());
    };
    let agent = pick(&agents, &wanted, "hearthloom agents charter")?;
    if !changing {
        if as_json {
            println!("{agent}");
        } else {
            println!("{}", charter_lines(agent));
        }
        return Ok(());
    }
    let res = client
        .post(
            "/v1/agents/charter",
            &json!({"id": agent["id"], "charter": body}),
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let mut shown = agent.clone();
    shown["charter"] = res["charter"].clone();
    println!("✓ {}", charter_lines(&shown));
    Ok(())
}

/* ————— envelope ————— */

#[derive(Default)]
pub struct EnvelopeChange {
    pub network: Option<String>,
    pub hosts: Option<Vec<String>>,
    pub write_paths: Option<Vec<String>>,
    pub secrets: Option<Vec<String>>,
    pub sandbox: Option<bool>,
    pub reset: bool,
}

impl EnvelopeChange {
    fn is_empty(&self) -> bool {
        self.network.is_none()
            && self.hosts.is_none()
            && self.write_paths.is_none()
            && self.secrets.is_none()
            && self.sandbox.is_none()
            && !self.reset
    }

    /// The whole envelope to send: the current one with the flags laid
    /// over it. Naming hosts implies `network: allowlist`; another network
    /// drops them.
    pub fn merged(&self, current: &Value) -> Value {
        let network = self
            .network
            .clone()
            .or_else(|| self.hosts.as_ref().map(|_| "allowlist".into()))
            .unwrap_or_else(|| current["network"].as_str().unwrap_or("open").to_string());
        let hosts = if network == "allowlist" {
            self.hosts
                .clone()
                .unwrap_or_else(|| strings(&current["hosts"]))
        } else {
            Vec::new()
        };
        json!({
            "network": network,
            "hosts": hosts,
            "write_paths": self.write_paths.clone().unwrap_or_else(|| strings(&current["write_paths"])),
            "secrets": self.secrets.clone().unwrap_or_else(|| strings(&current["secrets"])),
            "sandbox": self.sandbox.unwrap_or(current["sandbox"] == json!(true)),
        })
    }
}

fn envelope_lines(agent: &Value) -> String {
    let view = &agent["envelope"];
    let e = &view["envelope"];
    let mut out = format!(
        "{}  {} — network {}{}, sandbox {}{}",
        agent["id"].as_str().unwrap_or("?"),
        agent["name"].as_str().unwrap_or("?"),
        e["network"].as_str().unwrap_or("?"),
        match strings(&e["hosts"]).as_slice() {
            [] => String::new(),
            hosts => format!(" ({})", hosts.join(", ")),
        },
        if e["sandbox"] == json!(true) {
            "on"
        } else {
            "off"
        },
        if view["set"] == json!(true) {
            ""
        } else {
            " (the default)"
        },
    );
    if let Some(dir) = view["workdir"].as_str() {
        out.push_str(&format!("\n    working folder: {dir}"));
    }
    let writes = strings(&e["write_paths"]);
    if !writes.is_empty() {
        out.push_str(&format!("\n    may also write: {}", writes.join(", ")));
    }
    let secrets = strings(&e["secrets"]);
    out.push_str(&format!(
        "\n    secrets: {}",
        if secrets.is_empty() {
            "none".to_string()
        } else {
            secrets.join(", ")
        }
    ));
    let missing = strings(&view["secrets_missing"]);
    if !missing.is_empty() {
        out.push_str(&format!(
            " — not set on this node: {} (hearthloom agents secret set <NAME>)",
            missing.join(", ")
        ));
    }
    for note in strings(&view["enforcement"]["notes"]) {
        out.push_str(&format!("\n    ! {note}"));
    }
    out
}

pub async fn envelope(
    client: &Client,
    agent: Option<String>,
    change: EnvelopeChange,
    as_json: bool,
) -> Result<()> {
    let view = client.get("/v1/agents/envelope", &[]).await?;
    let agents = view["agents"].as_array().cloned().unwrap_or_default();
    let Some(wanted) = agent else {
        if !change.is_empty() {
            bail!("say which agent: hearthloom agents envelope <agent> --network …");
        }
        if as_json {
            println!("{view}");
            return Ok(());
        }
        if agents.is_empty() {
            println!("no Claude Code, Codex or Antigravity agents on this node");
        }
        for a in &agents {
            println!("{}", envelope_lines(a));
        }
        if view["support"]["sandbox"] != json!(true) {
            println!(
                "\nthe sandbox can't run on this machine: {}",
                view["support"]["why"].as_str().unwrap_or("?")
            );
        }
        return Ok(());
    };
    let agent = pick(&agents, &wanted, "hearthloom agents envelope")?;
    if change.is_empty() {
        if as_json {
            println!("{agent}");
        } else {
            println!("{}", envelope_lines(agent));
        }
        return Ok(());
    }
    let envelope = if change.reset {
        Value::Null
    } else {
        change.merged(&agent["envelope"]["envelope"])
    };
    let res = client
        .post(
            "/v1/agents/envelope",
            &json!({"id": agent["id"], "envelope": envelope}),
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let mut shown = agent.clone();
    shown["envelope"] = res["envelope"].clone();
    println!("✓ {}", envelope_lines(&shown));
    Ok(())
}

/* ————— run secrets ————— */

pub enum SecretOp {
    List,
    Set(String),
    Forget(String),
}

pub async fn secret(client: &Client, op: SecretOp, as_json: bool) -> Result<()> {
    use std::io::{IsTerminal, Read};
    match op {
        SecretOp::List => {
            let view = client.get("/v1/agents/secrets", &[]).await?;
            if as_json {
                println!("{view}");
                return Ok(());
            }
            let list = view["secrets"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("no run secrets on this node (hearthloom agents secret set <NAME>)");
            }
            for s in &list {
                let used = strings(&s["used_by"]);
                println!(
                    "{}{}",
                    s["name"].as_str().unwrap_or("?"),
                    if used.is_empty() {
                        "  (no agent names it)".to_string()
                    } else {
                        format!("  → {}", used.join(", "))
                    }
                );
            }
        }
        SecretOp::Set(name) => {
            // stdin, never argv: shell history and `ps` would keep it
            let value = if std::io::stdin().is_terminal() {
                crate::ops::prompt_secret(&format!("value for {name}"))?
            } else {
                let mut value = String::new();
                std::io::stdin().read_to_string(&mut value)?;
                value.trim().to_string()
            };
            if value.is_empty() {
                bail!("no value — type it at the prompt, or pipe it in (to forget one: secret forget {name})");
            }
            let res = client
                .post("/v1/agents/secrets", &json!({"name": name, "value": value}))
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!(
                    "✓ {} sealed on this node — name it in an agent's envelope to hand it to that agent's runs",
                    res["name"].as_str().unwrap_or("?")
                );
            }
        }
        SecretOp::Forget(name) => {
            let res = client
                .post("/v1/agents/secrets", &json!({"name": name, "value": ""}))
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!("✓ {} forgotten", res["name"].as_str().unwrap_or("?"));
            }
        }
    }
    Ok(())
}

/* ————— chain ————— */

pub struct Chain {
    pub fetch_agent: String,
    pub fetch: String,
    pub agent: String,
    pub task: String,
    pub needs: Vec<String>,
}

pub async fn chain(client: &Client, chain: Chain, as_json: bool) -> Result<()> {
    let res = client
        .post(
            "/v1/agents/chain",
            &json!({
                "fetch": {"agent": chain.fetch_agent, "task": chain.fetch},
                "act": {"agent": chain.agent, "task": chain.task, "needs": chain.needs},
            }),
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    for (what, card) in [("fetch", &res["fetch"]), ("then", &res["act"])] {
        println!(
            "{what}: {} → {} — {}",
            card["agent"]["name"].as_str().unwrap_or("?"),
            card["task"]["request"].as_str().unwrap_or("?"),
            card["task"]["status"].as_str().unwrap_or("?"),
        );
    }
    println!(
        "the second task waits for the fetch, is told its output as quoted data, and asks for \
         your OK before it runs (☰ → Agents)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_flags_lay_over_the_current_envelope() {
        let current = json!({"network": "allowlist", "hosts": ["api.example.com"],
                             "write_paths": ["/srv/build"], "secrets": ["DEPLOY_TOKEN"], "sandbox": true});
        let none = EnvelopeChange {
            network: Some("none".into()),
            ..Default::default()
        };
        let out = none.merged(&current);
        assert_eq!(out["network"], "none");
        assert_eq!(out["hosts"], json!([]));
        assert_eq!(
            out["secrets"],
            json!(["DEPLOY_TOKEN"]),
            "untouched lists stay"
        );
        assert_eq!(out["sandbox"], true);
        let hosts = EnvelopeChange {
            hosts: Some(vec!["docs.example.org".into()]),
            sandbox: Some(false),
            ..Default::default()
        };
        let out = hosts.merged(&json!({"network": "open"}));
        assert_eq!(out["network"], "allowlist", "naming hosts implies them");
        assert_eq!(out["sandbox"], false);
        // a charter change sends only what it names
        let change = CharterChange {
            ask: Some(true),
            budget: Some(None),
            ..Default::default()
        };
        assert_eq!(
            change.body(),
            json!({"ask_may_use": true, "budget_usd": null})
        );
        assert_eq!(budget("$25").unwrap(), Some(25.0));
        assert_eq!(budget("none").unwrap(), None);
        assert!(budget("-3").is_err());
        assert!(switch("maybe").is_err());
    }
}
