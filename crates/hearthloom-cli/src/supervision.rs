//! `hearthloom agents roster | stop | start` (v80): the owner's view over
//! every agent, and the switch that stops one — through the HTTP API.
//! The roster shows how each agent is set up only with your vault unlocked
//! (`hearthloom vault unlock`); stopping needs only you; starting again
//! needs the vault unlocked, like the rest of how agents are set up.
use anyhow::Result;
use serde_json::{json, Value};

use crate::client::Client;

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn when(t: &str) -> String {
    t.get(..16).unwrap_or(t).replace('T', " ")
}

/// One agent's card, as lines.
fn card(a: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let host = &a["host"];
    let live = if host["live"] == json!(true) {
        "live"
    } else {
        "offline"
    };
    out.push(format!(
        "{}  ({}, {}) on {} [{live}]{}",
        s(a, "name"),
        s(a, "harness_label"),
        s(a, "id"),
        s(host, "node"),
        if host["moving"] == json!(true) {
            " — being moved"
        } else {
            ""
        }
    ));
    if a["stopped"].is_object() {
        out.push(format!(
            "  STOPPED {} — {}",
            when(s(&a["stopped"], "at")),
            s(&a["stopped"], "why")
        ));
        if let Some(reach) = a["stopped"]["reach"].as_str() {
            out.push(format!("  {reach}"));
        }
        if host["knows_stop"] == json!(false) && host["node"] != json!("") {
            out.push(format!(
                "  its host, {}, runs an older Hearthloom that doesn't know the stop: \
                 update it",
                s(host, "node")
            ));
        }
    }
    if let Some(c) = a.get("charter").filter(|c| c.is_object()) {
        let role = s(c, "role");
        if !role.is_empty() {
            out.push(format!("  role: {role}"));
        }
        if let Some(budget) = c["budget_usd"].as_f64() {
            let spent = c["spent_usd"].as_f64().unwrap_or(0.0);
            let sub = c["spent_subscription_usd"].as_f64().unwrap_or(0.0);
            out.push(format!(
                "  budget: ${spent:.2} of ${budget:.2} this month{}",
                if sub > 0.0 {
                    format!(" (${sub:.2} estimated, subscription)")
                } else {
                    String::new()
                }
            ));
        }
        out.push(format!(
            "  Ask {}",
            if c["ask_may_use"] == json!(true) {
                "may use it"
            } else {
                "doesn't use it"
            }
        ));
    }
    if let Some(c) = a.get("clearance").filter(|c| c.is_object()) {
        out.push(format!("  reads: {}", s(c, "says")));
        let list = |k: &str| -> String {
            c[k].as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        };
        let talk = list("talk");
        if !talk.is_empty() {
            out.push(format!("  may message: {talk}"));
        }
        let boards = list("boards");
        if !boards.is_empty() {
            out.push(format!("  boards: {boards}"));
        }
    }
    if let Some(e) = a.get("envelope").filter(|e| e.is_object()) {
        let host = s(e, "from_host");
        let on = if host.is_empty() {
            "on this machine".to_string()
        } else {
            format!("on {host}")
        };
        if e["unknown"] == json!(true) {
            out.push(format!("  envelope: not known here — {}", s(e, "why")));
        } else {
            out.push(format!(
                "  envelope: network {} — {}{}",
                s(e, "network"),
                if e["enforced"] == json!(true) {
                    format!("held by the sandbox {on}")
                } else {
                    format!("NOT enforced {on}")
                },
                if s(e, "as_of").is_empty() {
                    String::new()
                } else {
                    format!(
                        " (as {host} said {} UTC{})",
                        when(s(e, "as_of")),
                        if e["host_live"] == json!(true) {
                            ""
                        } else {
                            "; it's offline now"
                        }
                    )
                }
            ));
        }
    }
    for o in a["orders"].as_array().into_iter().flatten() {
        out.push(format!(
            "  order {}: {}{}{}",
            s(o, "name"),
            s(o, "state"),
            if s(o, "why").is_empty() {
                String::new()
            } else {
                format!(" — {}", s(o, "why"))
            },
            if s(o, "next_run").is_empty() {
                String::new()
            } else {
                format!(" (next {} UTC)", when(s(o, "next_run")))
            }
        ));
    }
    if let Some(r) = a.get("last_report").filter(|r| r.is_object()) {
        out.push(format!(
            "  last report: {} ({}, {})",
            s(r, "title"),
            when(s(r, "at")),
            s(r, "episode_id")
        ));
    }
    for (label, key) in [("running", "running"), ("waiting", "queued")] {
        for t in a[key].as_array().into_iter().flatten() {
            out.push(format!(
                "  {label}: {} {}{}",
                s(t, "id"),
                s(t, "request"),
                t["waiting"]
                    .as_str()
                    .map(|w| format!(" — {w}"))
                    .unwrap_or_default()
            ));
        }
    }
    // the newest waiting tasks are listed; the count is all of them
    let listed = a["queued"].as_array().map_or(0, |q| q.len()) as u64;
    let unlisted = a["queued_total"]
        .as_u64()
        .unwrap_or(listed)
        .saturating_sub(listed);
    if unlisted > 0 {
        out.push(format!("  and {unlisted} more waiting"));
    }
    for ap in a["approvals"].as_array().into_iter().flatten() {
        out.push(format!(
            "  waits for your OK: {} {}",
            s(ap, "id"),
            s(ap, "summary")
        ));
    }
    let unread = a["unread"].as_i64().unwrap_or(0);
    if unread > 0 {
        out.push(format!("  unread messages: {unread}"));
    }
    out
}

/// `hearthloom agents roster`.
pub async fn roster(client: &Client, as_json: bool) -> Result<()> {
    let r = client.get("/v1/agents/roster", &[]).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    let agents = r["agents"].as_array().cloned().unwrap_or_default();
    if agents.is_empty() {
        println!("No agents yet.");
    }
    for a in &agents {
        for line in card(a) {
            println!("{line}");
        }
        println!();
    }
    if r["locked"] == json!(true) {
        println!(
            "(Vault locked: how each agent is set up — charter, spend, clearance, boards, \
             envelope — and private reports show once you run `hearthloom vault unlock`.)"
        );
    }
    Ok(())
}

/// `hearthloom agents stop <agent> [--why …]`.
pub async fn stop(client: &Client, agent: &str, why: Option<String>, as_json: bool) -> Result<()> {
    let r = client
        .post(
            "/v1/agents/stop",
            &json!({"id": agent, "why": why.unwrap_or_default()}),
        )
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    println!(
        "Stopped {}: {} task(s) ended ({} running), {} standing order(s) paused, {} \
         approval(s) declined. Nothing of it runs until `hearthloom agents start {}`.",
        s(&r["agent"], "name"),
        r["cancelled"].as_u64().unwrap_or(0),
        r["running_stopped"].as_u64().unwrap_or(0),
        r["orders_paused"].as_u64().unwrap_or(0),
        r["approvals_denied"].as_u64().unwrap_or(0),
        s(&r["agent"], "name"),
    );
    if let Some(not_ended) = r["not_ended"].as_str() {
        println!("{not_ended}.");
    }
    if r["host_knows_stop"] == json!(false) {
        println!(
            "Its host runs an older Hearthloom that doesn't know the stop: update that node — \
             until then, work started there ends only when it syncs the cancellation."
        );
    }
    Ok(())
}

/// `hearthloom agents start <agent>`.
pub async fn start(client: &Client, agent: &str, as_json: bool) -> Result<()> {
    let r = client
        .post("/v1/agents/start", &json!({"id": agent}))
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    println!(
        "Started {} again. Its standing orders stay paused until you resume them \
         (`hearthloom orders resume <order>`).",
        s(&r["agent"], "name")
    );
    Ok(())
}
