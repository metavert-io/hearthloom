//! `hearthloom agents tasks` and `agents task`: what an agent is doing and
//! did, and one task whole (`/v1/agents/tasks`).
use anyhow::{bail, Result};
use serde_json::Value;

use crate::client::Client;

#[derive(clap::Args, Debug)]
pub struct Which {
    /// Only this agent's (name or id); every agent's without it.
    pub agent: Option<String>,
    /// Which of them: now, finished, unfinished or all.
    #[arg(long, default_value = "all", value_parser = ["now", "finished", "unfinished", "all"])]
    pub state: String,
    /// How many of those that ended (at most 100).
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// Go on where the page before stopped (it prints the words to use).
    #[arg(long)]
    pub before: Option<String>,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn when(at: &str) -> String {
    at.get(..16).unwrap_or(at).replace('T', " ")
}

fn how_long(seconds: &Value) -> Option<String> {
    let n = seconds.as_i64()?;
    Some(match n {
        0..=89 => format!("{n} s"),
        90..=5399 => format!("{} min", (n + 30) / 60),
        _ => format!("{:.1} h", n as f64 / 3600.0),
    })
}

fn who_asked(from: &Value) -> String {
    let name = s(from, "name");
    match s(from, "kind") {
        "you" => "you".into(),
        "ask" => "Ask".into(),
        "schedule" => format!("the schedule \"{name}\""),
        _ => name.into(),
    }
}

/// One task as the list shows it.
fn lines(t: &Value, named: bool) -> String {
    let mut first = vec![s(t, "id").to_string()];
    let at = [s(t, "finished"), s(t, "started")]
        .into_iter()
        .find(|t| !t.is_empty());
    first.extend(at.map(|at| format!("{} UTC", when(at))));
    if named {
        first.push(s(&t["agent"], "name").into());
    }
    first.push(s(t, "line").into());
    let mut second = vec![s(t, "says").to_string()];
    second.extend(how_long(&t["seconds"]));
    second.push(format!("asked by {}", who_asked(&t["from"])));
    if let Some(of) = t["checks"]["of"].as_u64() {
        second.push(format!("{} of {of} checks passed", t["checks"]["passed"]));
    }
    let mut out = format!("{}\n    {}", first.join("  "), second.join("  "));
    if t["report_closed"] == true {
        out.push_str("\n    [what it said is in the vault: hearthloom vault unlock]");
    }
    for line in s(t, "excerpt").lines().filter(|l| !l.trim().is_empty()) {
        out.push_str(&format!("\n    | {line}"));
    }
    out
}

pub async fn list(client: &Client, which: &Which, as_json: bool) -> Result<()> {
    if !(1..=100).contains(&which.limit) {
        bail!("--limit is 1 to 100");
    }
    let mut query = vec![
        ("state", which.state.clone()),
        ("limit", which.limit.to_string()),
    ];
    for (key, value) in [("agent", &which.agent), ("before", &which.before)] {
        query.extend(value.clone().map(|v| (key, v)));
    }
    let page = client.get("/v1/agents/tasks", &query).await?;
    if as_json {
        println!("{page}");
        return Ok(());
    }
    let of = |key: &str| page[key].as_array().cloned().unwrap_or_default();
    let (open, ended) = (of("open"), of("tasks"));
    let counts = &page["counts"];
    println!(
        "{} now, {} finished, {} didn't finish",
        counts["now"], counts["finished"], counts["unfinished"]
    );
    for t in open.iter().chain(&ended) {
        println!("{}", lines(t, which.agent.is_none()));
    }
    if let Some(next) = page["next"].as_str() {
        println!("\nearlier ones: --before {next}");
    }
    Ok(())
}

/// What a task cost, in words; None when there is nothing to say of it.
fn cost(c: &Value) -> Option<String> {
    let models: Vec<&str> = c["models"]
        .as_array()?
        .iter()
        .filter_map(|m| m.as_str())
        .collect();
    let mut out = match c["usd"].as_f64() {
        Some(usd) => format!("${usd:.2}"),
        None => "not known".into(),
    };
    if c["estimated"] == true {
        out.push_str(", estimated from a subscription");
    }
    if c["usd"].is_f64() && c["unknown"] == true {
        out.push_str(", and a model with no price on file");
    }
    if !models.is_empty() {
        out.push_str(&format!(" ({})", models.join(", ")));
    }
    Some(out)
}

/// One task, whole.
fn whole(card: &Value) -> String {
    let (task, times) = (&card["task"], &card["times"]);
    let mut out = vec![format!("{}  {}", s(task, "id"), s(card, "line"))];
    let mut fact = |name: &str, value: String| {
        if !value.is_empty() {
            out.push(format!("  {name:<11} {value}"));
        }
    };
    fact("agent", s(&card["agent"], "name").into());
    fact("asked by", who_asked(&card["from"]));
    if card["todo"].is_object() {
        fact(
            "for",
            format!("{}  {}", s(&card["todo"], "id"), s(&card["todo"], "line")),
        );
    }
    fact("stands", s(card, "says").into());
    for (name, key) in [
        ("asked", "created"),
        ("started", "started"),
        ("ended", "finished"),
    ] {
        let at = s(times, key);
        if !at.is_empty() {
            fact(name, format!("{} UTC", when(at)));
        }
    }
    fact("took", how_long(&times["seconds"]).unwrap_or_default());
    fact("cost", cost(&card["cost"]).unwrap_or_default());
    fact("report", s(&card["report"], "episode").into());
    for t in card["next"].as_array().into_iter().flatten() {
        fact("then", format!("{}  {}", s(t, "id"), s(t, "line")));
    }
    out.push(format!("\nWhat was asked:\n{}", s(task, "request")));
    if card["report_closed"] == true {
        out.push("\nWhat it said is in the vault: hearthloom vault unlock".into());
    }
    for (title, key) in [("What it said", "result"), ("What went wrong", "error")] {
        if !s(task, key).trim().is_empty() {
            out.push(format!("\n{title}:\n{}", s(task, key)));
        }
    }
    out.join("\n")
}

pub async fn show(client: &Client, id: &str, as_json: bool) -> Result<()> {
    let path = format!("/v1/agents/tasks/{}", crate::recipes::path_part(id));
    let card = client.get(&path, &[]).await?;
    if as_json {
        println!("{card}");
    } else {
        println!("{}", whole(&card));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_a_task_reads_as_its_line_how_it_stands_and_its_beginning() {
        let t = json!({"id": "at_1", "agent": {"name": "Scout"}, "line": "Count the boats.",
            "from": {"kind": "schedule", "name": "Every Monday"}, "says": "Finished.",
            "finished": "2026-05-01T08:12:00Z", "seconds": 720, "report_closed": false,
            "checks": {"passed": 1, "of": 2}, "excerpt": "Twelve.\n\nTwo moored."});
        assert_eq!(
            lines(&t, true),
            "at_1  2026-05-01 08:12 UTC  Scout  Count the boats.\n    Finished.  12 min  asked by \
             the schedule \"Every Monday\"  1 of 2 checks passed\n    | Twelve.\n    | Two moored."
        );
    }

    #[test]
    fn test_a_cost_that_isnt_known_is_never_nothing() {
        let told = |c: Value| cost(&c);
        assert_eq!(told(Value::Null), None);
        assert_eq!(
            told(json!({"usd": null, "unknown": true, "models": []})).unwrap(),
            "not known"
        );
        assert_eq!(
            told(json!({"usd": 0.121, "estimated": true, "unknown": false, "models": ["opus"]}))
                .unwrap(),
            "$0.12, estimated from a subscription (opus)"
        );
    }

    #[test]
    fn test_a_closed_report_says_how_to_read_it() {
        let card = json!({"task": {"id": "at_1", "request": "Plan the week", "result": null},
            "line": "Plan the week", "from": {"kind": "you"}, "says": "Finished.",
            "report_closed": true, "times": {"created": "2026-05-01T08:00:00Z", "seconds": null}});
        let text = whole(&card);
        assert!(text.contains("What was asked:\nPlan the week"), "{text}");
        assert!(
            text.contains("vault unlock") && !text.contains("cost"),
            "{text}"
        );
    }
}
