//! Agent recipes and acceptance checks from the command line (0.5.102):
//! `hearthloom agents recipes list|show|new|draft|run` and `hearthloom
//! agents checks [answer <task> <check> yes|no]`. Everything goes through
//! the node's owner routes (agents/recipes.rs, agents/checks.rs); a run as a
//! standing order needs the vault open, as every order change does.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::client::Client;

/// A recipe's title or a task id as one segment of a request path.
pub(crate) fn path_part(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `key=value` pairs from `--field`.
pub fn fields(raw: &[String]) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for pair in raw {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| anyhow!("--field takes key=value, not {pair:?}"))?;
        out.insert(k.trim().to_string(), v.to_string());
    }
    Ok(out)
}

/// What a draft or a run is asked with.
pub struct Ask {
    pub fields: BTreeMap<String, String>,
    pub agent: Option<String>,
    pub order: bool,
    pub name: Option<String>,
    pub tz: Option<String>,
}

impl Ask {
    fn body(&self) -> Value {
        json!({
            "fields": self.fields, "agent": self.agent, "order": self.order,
            "name": self.name,
            "tz": self.tz.clone().unwrap_or_else(crate::orders::local_tz),
        })
    }
}

pub async fn list(client: &Client, as_json: bool) -> Result<()> {
    let res = client.get("/v1/agents/recipes", &[]).await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let recipes = res["recipes"].as_array().cloned().unwrap_or_default();
    if recipes.is_empty() {
        println!("no recipes yet — `hearthloom agents recipes new --title … --file recipe.md`");
    }
    for r in recipes {
        match r["problem"].as_str() {
            Some(p) => println!(
                "✗ {} — can't be read: {p}",
                r["title"].as_str().unwrap_or("?")
            ),
            None => println!(
                "· {} — {} (fields: {}; checks: {})",
                r["title"].as_str().unwrap_or("?"),
                r["summary"].as_str().unwrap_or(""),
                r["fields"]
                    .as_array()
                    .map(|f| f
                        .iter()
                        .filter_map(|x| x["key"].as_str())
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default(),
                r["checks"].as_array().map_or(0, Vec::len),
            ),
        }
    }
    Ok(())
}

pub async fn create(
    client: &Client,
    title: &str,
    file: &std::path::Path,
    private: bool,
    as_json: bool,
) -> Result<()> {
    let body =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let res = client
        .post(
            "/v1/agents/recipes",
            &json!({"title": title, "body": body, "private": private}),
        )
        .await?;
    if as_json {
        println!("{res}");
    } else {
        println!(
            "✓ saved the recipe {title} ({})",
            res["id"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}

fn print_draft(d: &Value) {
    println!(
        "→ {} ({})",
        d["agent"]["name"].as_str().unwrap_or("?"),
        d["agent"]["why"].as_str().unwrap_or("")
    );
    if d["hidden"].as_u64().unwrap_or(0) > 0 {
        println!(
            "  {} character(s) you couldn't see, marked below",
            d["hidden"]
        );
    }
    println!("  it will be told:");
    for line in d["objective_shown"].as_str().unwrap_or("").lines() {
        println!("    {line}");
    }
    for x in d["decisions"].as_array().into_iter().flatten() {
        println!(
            "  {}: {}",
            x["class"].as_str().unwrap_or("?"),
            x["decision"].as_str().unwrap_or("?")
        );
    }
    if let Some(why) = d["refused"].as_str() {
        println!("  ✗ its rules never allow {why}: nothing can be made from it");
    }
    for m in d["missing"].as_array().into_iter().flatten() {
        println!(
            "  ✗ it isn't given {} — nothing can be made until it is (`hearthloom agents tools …`)",
            m.as_str().unwrap_or("?")
        );
    }
    for c in d["checks"].as_array().into_iter().flatten() {
        match c["kind"].as_str() {
            Some("script") => println!(
                "  check: the script {} at {} passes (sandboxed, read-only, no network)",
                c["path"].as_str().unwrap_or("?"),
                c["commit"]
                    .as_str()
                    .unwrap_or("?")
                    .chars()
                    .take(12)
                    .collect::<String>()
            ),
            Some("file") => println!(
                "  check: {} is there, not empty{}",
                c["path"].as_str().unwrap_or("?"),
                if c["any_age"].as_bool() == Some(true) {
                    " (a file already there counts too)"
                } else {
                    ", and written since the task was made"
                }
            ),
            _ => println!(
                "  check: you're asked \"{}\"",
                c["question"].as_str().unwrap_or("?")
            ),
        }
    }
    if d["order"].is_object() {
        println!(
            "  a standing order \"{}\", schedule {}",
            d["order"]["name"].as_str().unwrap_or("?"),
            if d["order"]["schedule"].is_null() {
                "none (you start it)".to_string()
            } else {
                d["order"]["schedule"].to_string()
            }
        );
    }
    for n in d["notes"].as_array().into_iter().flatten() {
        println!("  note: {}", n.as_str().unwrap_or(""));
    }
}

pub async fn draft(client: &Client, recipe: &str, ask: &Ask, as_json: bool) -> Result<()> {
    let d = client
        .post(
            &format!("/v1/agents/recipes/{}/draft", path_part(recipe)),
            &ask.body(),
        )
        .await?;
    if as_json {
        println!("{d}");
    } else {
        print_draft(&d);
        println!("(nothing was made — `run` makes it)");
    }
    Ok(())
}

/// Make what a draft shows: the draft first, shown (or, for a script,
/// `--yes`), then the run held to it — the node refuses one whose draft
/// differs by then (`expect_*`).
pub async fn run(client: &Client, recipe: &str, ask: &Ask, yes: bool, as_json: bool) -> Result<()> {
    let d = client
        .post(
            &format!("/v1/agents/recipes/{}/draft", path_part(recipe)),
            &ask.body(),
        )
        .await?;
    if !as_json {
        print_draft(&d);
    }
    if d["refused"].is_string() || d["missing"].as_array().is_some_and(|m| !m.is_empty()) {
        bail!("nothing can be made from this draft");
    }
    if !yes {
        if as_json {
            bail!("pass --yes to make it from a script (`draft` shows what it would make)");
        }
        use std::io::Write;
        eprint!("make it? [y/N] ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim(), "y" | "Y" | "yes") {
            println!("nothing was made");
            return Ok(());
        }
    }
    let mut body = ask.body();
    body["expect_digest"] = d["recipe"]["digest"].clone();
    body["expect_objective"] = d["objective"].clone();
    body["expect_agent"] = d["agent"]["id"].clone();
    let res = client
        .post(
            &format!("/v1/agents/recipes/{}/run", path_part(recipe)),
            &body,
        )
        .await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    if res["order"].is_object() {
        println!(
            "✓ made the standing order {}",
            res["order"]["order"]["name"].as_str().unwrap_or("?")
        );
    } else {
        println!(
            "✓ handed to {} — {} (☰ → Agents)",
            res["task"]["agent"]["name"].as_str().unwrap_or("the agent"),
            res["task"]["task"]["status"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}

pub async fn checks(client: &Client, as_json: bool) -> Result<()> {
    let res = client.get("/v1/agents/checks", &[]).await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let tasks = res["tasks"].as_array().cloned().unwrap_or_default();
    if tasks.is_empty() {
        println!("no task carries checks yet");
    }
    for t in tasks {
        let c = &t["checks"];
        println!(
            "{} — {} ({}): {}",
            t["id"].as_str().unwrap_or("?"),
            t["agent"].as_str().unwrap_or("an agent"),
            t["status"].as_str().unwrap_or("?"),
            c["verdict"].as_str().unwrap_or("?")
        );
        for x in c["checks"].as_array().into_iter().flatten() {
            let said = match (x["answered"].as_bool(), x["passed"].as_bool()) {
                (Some(true), Some(true)) => "✓",
                (Some(true), Some(false)) => "✗",
                (Some(true), None) => "?",
                _ => "…",
            };
            let what = match x["check"]["kind"].as_str() {
                Some("file") => x["check"]["path"].as_str().unwrap_or("?").to_string(),
                Some("script") => format!("script {}", x["check"]["path"].as_str().unwrap_or("?")),
                _ => format!("ask: {}", x["check"]["question"].as_str().unwrap_or("?")),
            };
            println!(
                "  {said} [{}] {what}{}",
                x["index"],
                x["note"]
                    .as_str()
                    .map(|n| format!(" — {n}"))
                    .unwrap_or_default()
            );
        }
    }
    Ok(())
}

pub async fn answer(
    client: &Client,
    task: &str,
    index: usize,
    answer: &str,
    note: Option<&str>,
    as_json: bool,
) -> Result<()> {
    let passed = match answer {
        "yes" | "y" | "pass" => true,
        "no" | "n" | "fail" => false,
        other => bail!("answer yes or no, not {other:?}"),
    };
    let res = client
        .post(
            &format!("/v1/agents/tasks/{}/checks", path_part(task)),
            &json!({"index": index, "passed": passed, "note": note.unwrap_or("")}),
        )
        .await?;
    if as_json {
        println!("{res}");
    } else {
        println!(
            "✓ recorded — the task's checks now: {}",
            res["verdict"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}
