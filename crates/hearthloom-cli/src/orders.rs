//! `hearthloom orders …` — standing orders (v78): work an agent does
//! without being asked each time, on a schedule (daily at a time, weekly on
//! a day, every N hours) or a trigger (new memories of a source, a
//! notification from a named origin, a bus topic), reporting back as the
//! agent's own memory. An order can be kept as a PROCEDURE: a script of the
//! git repository in the agent's working folder that Hearthloom runs with no
//! model call — the commit you approved, read from git, never the folder's
//! files (`approve-procedure` shows what a new commit changes — files and
//! line counts — before you approve it). Moving an agent pauses its orders;
//! resume them on the node it landed on.
//!
//! Every run is a governed task: your agent policy, its clearance, its
//! charter and its envelope decide it. Reading needs the owner; every
//! change needs the vault unlocked too.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::client::Client;

/// What an `add` or `edit` sets (None = leave as it is).
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Spec {
    pub agent: Option<String>,
    pub name: Option<String>,
    pub objective: Option<String>,
    pub report: Option<String>,
    pub daily: Option<String>,
    pub weekly: Option<String>,
    pub every_hours: Option<u32>,
    pub tz: Option<String>,
    pub no_schedule: bool,
    pub on_episode: Option<String>,
    pub episode_kind: Option<String>,
    pub on_notification: Option<String>,
    pub key_prefix: Option<String>,
    pub on_topic: Option<String>,
    pub at_most_every: Option<u32>,
    pub no_trigger: bool,
    pub procedure: Option<String>,
    pub timeout: Option<u64>,
    pub no_procedure: bool,
    pub needs: Option<String>,
    pub paused: bool,
}

pub enum Op {
    List,
    Show(String),
    Add(Spec),
    Edit(String, Spec),
    Pause(String),
    Resume(String),
    RunNow(String),
    InputsChanged(String),
    Approve {
        order: String,
        commit: Option<String>,
        yes: bool,
    },
    Remove {
        order: String,
        yes: bool,
    },
    Checks {
        order: String,
        checks: Vec<String>,
        clear: bool,
    },
}

/// This machine's time zone name, for a schedule given without one.
pub(crate) fn local_tz() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':').trim();
        if !tz.is_empty() && !tz.starts_with('/') {
            return tz.to_string();
        }
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let p = p.to_string_lossy().into_owned();
            p.split_once("zoneinfo/").map(|(_, tz)| tz.to_string())
        })
        .filter(|tz| !tz.is_empty())
        .unwrap_or_else(|| "UTC".into())
}

/// The request body for this spec (only what it names).
pub fn body(spec: &Spec, creating: bool) -> Result<Value> {
    let mut out = serde_json::Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.into(), v);
    };
    if let Some(a) = &spec.agent {
        put("agent", json!(a));
    }
    if let Some(n) = &spec.name {
        put("name", json!(n));
    }
    if let Some(o) = &spec.objective {
        put("objective", json!(o));
    }
    if let Some(r) = &spec.report {
        put("report", json!(r));
    }
    let tz = || spec.tz.clone().unwrap_or_else(local_tz);
    let schedules = [
        spec.daily.is_some(),
        spec.weekly.is_some(),
        spec.every_hours.is_some(),
        spec.no_schedule,
    ];
    if schedules.iter().filter(|s| **s).count() > 1 {
        bail!("give one of --daily, --weekly, --every-hours or --no-schedule");
    }
    if let Some(at) = &spec.daily {
        put("schedule", json!({"kind": "daily", "at": at, "tz": tz()}));
    } else if let Some(w) = &spec.weekly {
        let Some((day, at)) = w.split_once('@') else {
            bail!("--weekly is DAY@HH:MM, like mon@09:00");
        };
        put(
            "schedule",
            json!({"kind": "weekly", "day": day, "at": at, "tz": tz()}),
        );
    } else if let Some(n) = spec.every_hours {
        put("schedule", json!({"kind": "hours", "every": n}));
    } else if spec.no_schedule {
        put("schedule", Value::Null);
    }
    let triggers = [
        spec.on_episode.is_some(),
        spec.on_notification.is_some(),
        spec.on_topic.is_some(),
        spec.no_trigger,
    ];
    if triggers.iter().filter(|t| **t).count() > 1 {
        bail!("give one of --on-episode, --on-notification, --on-topic or --no-trigger");
    }
    let mut trigger = if let Some(source) = &spec.on_episode {
        let mut t = json!({"kind": "episode", "source": source});
        if let Some(k) = &spec.episode_kind {
            t["episode_kind"] = json!(k);
        }
        Some(t)
    } else if let Some(origin) = &spec.on_notification {
        Some(json!({"kind": "notification", "origin": origin,
                    "key_prefix": spec.key_prefix.clone().unwrap_or_default()}))
    } else {
        spec.on_topic
            .as_ref()
            .map(|topic| json!({"kind": "topic", "topic": topic}))
    };
    if let (Some(t), Some(m)) = (trigger.as_mut(), spec.at_most_every) {
        t["every_minutes"] = json!(m);
    }
    match (trigger, spec.no_trigger) {
        (Some(t), _) => put("trigger", t),
        (None, true) => put("trigger", Value::Null),
        _ if spec.at_most_every.is_some() => {
            bail!(
                "--at-most-every goes with a trigger (--on-episode, --on-notification, --on-topic)"
            )
        }
        _ => {}
    }
    if spec.procedure.is_some() && spec.no_procedure {
        bail!("give --procedure or --no-procedure, not both");
    }
    if let Some(path) = &spec.procedure {
        let mut p = json!({"path": path});
        if let Some(t) = spec.timeout {
            p["timeout_secs"] = json!(t);
        }
        put("procedure", p);
    } else if spec.no_procedure {
        put("procedure", Value::Null);
    }
    if let Some(needs) = &spec.needs {
        let list: Vec<String> = needs
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        put("needs", json!(list));
    }
    if creating {
        put("enabled", json!(!spec.paused));
    }
    Ok(Value::Object(out))
}

/// The order the user named: its id, or a name only one order has.
async fn find(client: &Client, wanted: &str) -> Result<String> {
    let list = client.get("/v1/orders", &[]).await?;
    let orders: Vec<&Value> = list["orders"].as_array().into_iter().flatten().collect();
    if let Some(o) = orders
        .iter()
        .find(|o| o["order"]["id"].as_str() == Some(wanted))
    {
        return Ok(o["order"]["id"].as_str().unwrap_or(wanted).to_string());
    }
    let named: Vec<&&Value> = orders
        .iter()
        .filter(|o| {
            o["order"]["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
        })
        .collect();
    match named.as_slice() {
        [one] => Ok(one["order"]["id"].as_str().unwrap_or("").to_string()),
        [] => bail!("no order {wanted:?} (see: hearthloom orders list)"),
        _ => bail!("more than one order is called {wanted:?} — give its id"),
    }
}

fn line(view: &Value) -> String {
    let o = &view["order"];
    let when = [
        view["schedule_text"].as_str(),
        view["trigger_text"].as_str(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("; ");
    let mut out = format!(
        "{}  {}  [{}] {} — {}",
        o["id"].as_str().unwrap_or("?"),
        o["name"].as_str().unwrap_or("?"),
        view["state"].as_str().unwrap_or("?"),
        view["agent"]["name"].as_str().unwrap_or("(agent gone)"),
        if when.is_empty() { "never" } else { &when },
    );
    if let Some(why) = view["why"].as_str().filter(|w| !w.is_empty()) {
        out.push_str(&format!("\n    {why}"));
    }
    if let Some(last) = view["last_run"].as_object() {
        out.push_str(&format!(
            "\n    last run: {} {} ({})",
            last.get("kind").and_then(|v| v.as_str()).unwrap_or("?"),
            last.get("at").and_then(|v| v.as_str()).unwrap_or("?"),
            last.get("status").and_then(|v| v.as_str()).unwrap_or("?"),
        ));
    }
    if let Some(next) = view["next_run"].as_str() {
        out.push_str(&format!("\n    next run: {next}"));
    }
    if let Some(p) = view["procedure"].as_object() {
        out.push_str(&format!(
            "\n    procedure: {} at {}",
            p.get("path").and_then(|v| v.as_str()).unwrap_or("?"),
            p.get("commit")
                .and_then(|v| v.as_str())
                .map(|c| c.get(..12).unwrap_or(c).to_string())
                .unwrap_or_else(|| "(not approved yet)".into()),
        ));
    }
    out
}

fn diff_lines(summary: &Value) -> String {
    let mut out = format!(
        "{} file(s), +{} −{} lines (from {} to {})",
        summary["file_count"].as_u64().unwrap_or(0),
        summary["added"].as_u64().unwrap_or(0),
        summary["removed"].as_u64().unwrap_or(0),
        summary["from"]
            .as_str()
            .map(|c| c.get(..12).unwrap_or(c))
            .unwrap_or("?"),
        summary["to"]
            .as_str()
            .map(|c| c.get(..12).unwrap_or(c))
            .unwrap_or("?"),
    );
    for f in summary["files"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "\n    {:>6} {:>6}  {}",
            format!("+{}", f["added"].as_str().unwrap_or("-")),
            format!("−{}", f["removed"].as_str().unwrap_or("-")),
            f["path"].as_str().unwrap_or("?"),
        ));
    }
    if summary["file_count"].as_u64() > summary["shown"].as_u64() {
        out.push_str("\n    … more files not shown");
    }
    out
}

pub async fn run(client: &Client, op: Op, as_json: bool) -> Result<()> {
    let show = |v: &Value| {
        if as_json {
            println!("{v}");
        } else {
            println!("{}", line(v));
        }
    };
    match op {
        Op::List => {
            let res = client.get("/v1/orders", &[]).await?;
            if as_json {
                println!("{res}");
                return Ok(());
            }
            let orders = res["orders"].as_array().cloned().unwrap_or_default();
            if orders.is_empty() {
                println!(
                    "no standing orders — e.g. hearthloom orders add --agent <agent> --name \
                     daily-digest --objective \"…\" --daily 07:30"
                );
            }
            for o in &orders {
                println!("{}", line(o));
            }
        }
        Op::Show(wanted) => {
            let id = find(client, &wanted).await?;
            let res = client.get(&format!("/v1/orders/{id}"), &[]).await?;
            if as_json {
                println!("{res}");
                return Ok(());
            }
            println!("{}", line(&res));
            let o = &res["order"];
            println!("\n  objective: {}", o["objective"].as_str().unwrap_or(""));
            if let Some(r) = o["report"].as_str().filter(|r| !r.is_empty()) {
                println!("  report: {r}");
            }
            if let Some(p) = res["procedure_status"].as_object() {
                if p.get("here") == Some(&json!(true)) {
                    println!(
                        "  envelope: {}",
                        if p.get("enforced") == Some(&json!(true)) {
                            "held by the sandbox".to_string()
                        } else {
                            format!(
                                "UNENFORCED — each run asks first. {}",
                                p.get("notes")
                                    .and_then(|n| n.as_array())
                                    .map(|n| n
                                        .iter()
                                        .filter_map(|x| x.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" "))
                                    .unwrap_or_default()
                            )
                        }
                    );
                    if let Some(pending) = p.get("pending").filter(|v| v.get("files").is_some()) {
                        println!("  the folder is at a commit you haven't approved:");
                        println!("    {}", diff_lines(pending).replace('\n', "\n  "));
                    }
                }
            }
            println!("\n  recent runs:");
            for r in res["runs"].as_array().into_iter().flatten() {
                println!(
                    "    {}  {} {}  {}{}",
                    r["id"].as_str().unwrap_or("?"),
                    r["kind"].as_str().unwrap_or("?"),
                    r["at"].as_str().unwrap_or("?"),
                    r["status"].as_str().unwrap_or("?"),
                    r["error"]
                        .as_str()
                        .filter(|e| !e.is_empty())
                        .map(|e| format!(" — {e}"))
                        .unwrap_or_default()
                );
            }
        }
        Op::Add(spec) => {
            if spec.agent.is_none() || spec.name.is_none() || spec.objective.is_none() {
                bail!("an order needs --agent, --name and --objective");
            }
            let res = client.post("/v1/orders", &body(&spec, true)?).await?;
            show(&res);
        }
        Op::Edit(wanted, spec) => {
            let id = find(client, &wanted).await?;
            let body = body(&spec, false)?;
            if body.as_object().is_some_and(|b| b.is_empty()) {
                bail!("say what to change (see: hearthloom orders edit --help)");
            }
            let res = client.post(&format!("/v1/orders/{id}"), &body).await?;
            show(&res);
        }
        Op::Pause(wanted) => {
            let id = find(client, &wanted).await?;
            show(
                &client
                    .post(&format!("/v1/orders/{id}/pause"), &json!({}))
                    .await?,
            );
        }
        Op::Resume(wanted) => {
            let id = find(client, &wanted).await?;
            show(
                &client
                    .post(&format!("/v1/orders/{id}/resume"), &json!({}))
                    .await?,
            );
        }
        Op::RunNow(wanted) => {
            let id = find(client, &wanted).await?;
            let card = client
                .post(&format!("/v1/orders/{id}/run"), &json!({}))
                .await?;
            print_card(&card, as_json);
        }
        Op::InputsChanged(wanted) => {
            let id = find(client, &wanted).await?;
            let card = client
                .post(&format!("/v1/orders/{id}/inputs-changed"), &json!({}))
                .await?;
            print_card(&card, as_json);
        }
        Op::Approve { order, commit, yes } => {
            let id = find(client, &order).await?;
            let detail = client.get(&format!("/v1/orders/{id}"), &[]).await?;
            let status = &detail["procedure_status"];
            if status.is_null() {
                bail!("that order has no procedure");
            }
            if status["here"] != json!(true) {
                bail!("its agent lives on another node — approve it there (--url), where its folder is");
            }
            let head = status["head"].as_str().map(String::from);
            let commit = commit.or(head.clone()).ok_or_else(|| {
                anyhow::anyhow!("its folder has no commit yet — commit the procedure first")
            })?;
            if !yes {
                if as_json {
                    println!("{detail}");
                    return Ok(());
                }
                match status.get("pending").filter(|p| p.get("files").is_some()) {
                    Some(pending) if head.as_deref() == Some(commit.as_str()) => {
                        println!("{}", diff_lines(pending));
                    }
                    _ if status["commit"].as_str() == Some(commit.as_str()) => {
                        println!("that commit is already approved");
                        return Ok(());
                    }
                    _ => println!(
                        "(what a commit other than the folder's own changes isn't shown here)"
                    ),
                }
                println!(
                    "\nReview it, then approve with:\n  hearthloom orders approve-procedure {id} --commit {commit} --yes"
                );
                return Ok(());
            }
            let res = client
                .post(
                    &format!("/v1/orders/{id}/procedure"),
                    &json!({"commit": commit}),
                )
                .await?;
            show(&res);
        }
        Op::Checks {
            order,
            checks,
            clear,
        } => {
            if checks.is_empty() && !clear {
                anyhow::bail!("name the checks with --check, or drop them with --clear");
            }
            let id = find(client, &order).await?;
            let res = client
                .post(
                    &format!("/v1/orders/{id}/checks"),
                    &json!({"checks": if clear { Vec::new() } else { checks }}),
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!(
                    "✓ its runs from now on carry {} check(s)",
                    res["checks"].as_array().map_or(0, Vec::len)
                );
            }
        }
        Op::Remove { order, yes } => {
            let id = find(client, &order).await?;
            if !yes {
                println!(
                    "this deletes the order on every node (its past runs stay, as history); \
                     to go ahead:\n  hearthloom orders rm {id} --yes"
                );
                return Ok(());
            }
            let res = client.delete(&format!("/v1/orders/{id}"), &[]).await?;
            if as_json {
                println!("{res}");
            } else {
                println!(
                    "deleted {}",
                    res["name"]
                        .as_str()
                        .unwrap_or(res["deleted"].as_str().unwrap_or(&id))
                );
            }
        }
    }
    Ok(())
}

fn print_card(card: &Value, as_json: bool) {
    if as_json {
        println!("{card}");
        return;
    }
    let task = &card["task"];
    println!(
        "{}  {}{}",
        task["id"].as_str().unwrap_or("?"),
        task["status"].as_str().unwrap_or("?"),
        match task["status"].as_str() {
            Some("proposed") => " — waiting for your OK (☰ → Agents)",
            Some("queued") => " — cleared to run",
            Some("refused") => " — your settings refuse it",
            _ => "",
        }
    );
    if card["procedure"]["enforced"] == json!(false) {
        println!("  its envelope can't be held here: unenforced, so it asks first");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_spec_becomes_only_what_it_names() {
        let spec = Spec {
            agent: Some("Keeper".into()),
            name: Some("daily-digest".into()),
            objective: Some("Summarise.".into()),
            daily: Some("07:30".into()),
            tz: Some("UTC".into()),
            procedure: Some("bin/digest.sh".into()),
            timeout: Some(120),
            needs: Some("read, files".into()),
            ..Default::default()
        };
        let b = body(&spec, true).unwrap();
        assert_eq!(
            b["schedule"],
            json!({"kind": "daily", "at": "07:30", "tz": "UTC"})
        );
        assert_eq!(
            b["procedure"],
            json!({"path": "bin/digest.sh", "timeout_secs": 120})
        );
        assert_eq!(b["needs"], json!(["read", "files"]));
        assert_eq!(b["enabled"], json!(true));
        assert!(b.get("trigger").is_none());
        let edit = body(
            &Spec {
                no_schedule: true,
                on_notification: Some("plugin:scanner".into()),
                key_prefix: Some("act-now:".into()),
                at_most_every: Some(30),
                ..Default::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(edit["schedule"], Value::Null);
        assert_eq!(
            edit["trigger"],
            json!({"kind": "notification", "origin": "plugin:scanner",
                   "key_prefix": "act-now:", "every_minutes": 30})
        );
        assert!(edit.get("enabled").is_none() && edit.get("name").is_none());
        let weekly = body(
            &Spec {
                weekly: Some("mon@09:00".into()),
                tz: Some("Europe/Paris".into()),
                ..Default::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(weekly["schedule"]["day"], "mon");
        for bad in [
            Spec {
                daily: Some("07:30".into()),
                every_hours: Some(2),
                ..Default::default()
            },
            Spec {
                weekly: Some("monday".into()),
                ..Default::default()
            },
            Spec {
                at_most_every: Some(10),
                ..Default::default()
            },
            Spec {
                on_topic: Some("mail.matched".into()),
                on_episode: Some("git".into()),
                ..Default::default()
            },
        ] {
            assert!(body(&bad, false).is_err(), "{bad:?}");
        }
    }
}
