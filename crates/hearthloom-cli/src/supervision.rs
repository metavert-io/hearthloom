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

/// An agent's month (its card's `month`, vault open): the runs that ended
/// this month by how they ended, the share that needed your OK, and what it
/// spent — subscription runs as an estimate of what the API would charge.
/// A month the node couldn't read (`unavailable`) says so, never zeros.
fn month_lines(m: &Value) -> Vec<String> {
    if let Some(why) = m["unavailable"].as_str() {
        return vec![format!("  {}: {why}", s(m, "month"))];
    }
    let n = |k: &str| m[k].as_u64().unwrap_or(0);
    let usd = |k: &str| m["spend"][k].as_f64().unwrap_or(0.0);
    let mut runs = format!(
        "  {}: {} run{} ended — {} ok, {} failed, {} cancelled",
        s(m, "month"),
        n("runs"),
        if n("runs") == 1 { "" } else { "s" },
        n("ok"),
        n("failed"),
        n("cancelled"),
    );
    if n("stopped") > 0 {
        runs.push_str(&format!(" ({} by a stop)", n("stopped")));
    }
    if n("refused") > 0 {
        runs.push_str(&format!(", {} refused", n("refused")));
    }
    if let Some(share) = m["approval_share"].as_f64() {
        runs.push_str(&format!(
            "; {} ({:.0}%) needed your OK",
            n("needed_approval"),
            share * 100.0
        ));
    }
    let mut spent = format!("  spent this month: ${:.2}", usd("total_usd"));
    if usd("subscription_estimate_usd") > 0.0 {
        spent.push_str(&format!(
            " (${:.2} priced, ${:.2} estimated (subscription))",
            usd("priced_usd"),
            usd("subscription_estimate_usd")
        ));
    }
    vec![runs, spent]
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
            // a spend the node couldn't read is said so, never $0
            match c["spent_usd"].as_f64() {
                Some(spent) => {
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
                None => out.push(format!(
                    "  budget: ${budget:.2} this month (what it spent couldn't be read)"
                )),
            }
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
    if let Some(m) = a.get("month").filter(|m| m.is_object()) {
        out.extend(month_lines(m));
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
            "  last report: {} ({}; hearthloom agents task {})",
            s(r, "line"),
            when(s(r, "at")),
            s(r, "task")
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
            "(Vault locked: how each agent is set up — charter, this month's runs and spend, \
             clearance, boards, envelope — and private reports show once you run \
             `hearthloom vault unlock`.)"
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The month a card shows: every run counted by how it ended, the share
    /// that needed your OK, and subscription spend named as an estimate.
    #[test]
    fn test_a_cards_month_says_how_runs_ended_and_what_was_estimated() {
        let card = json!({
            "name": "research-agent", "harness_label": "Claude Code", "id": "ag_x",
            "host": {"node": "laptop", "live": true},
            "month": {
                "month": "2026-11", "runs": 7, "ok": 3, "failed": 1, "cancelled": 2,
                "stopped": 1, "refused": 1, "needed_approval": 3, "approval_share": 0.43,
                "spend": {"total_usd": 18.0, "priced_usd": 13.0, "subscription_estimate_usd": 5.0},
            },
        });
        let lines = super::card(&card).join("\n");
        assert!(
            lines.contains(
                "2026-11: 7 runs ended — 3 ok, 1 failed, 2 cancelled (1 by a stop), 1 refused; \
                 3 (43%) needed your OK"
            ),
            "{lines}"
        );
        assert!(
            lines.contains(
                "spent this month: $18.00 ($13.00 priced, $5.00 estimated (subscription))"
            ),
            "{lines}"
        );
        // no runs: no share to speak of
        let quiet = month_lines(&json!({"month": "2026-11", "runs": 0, "spend": {}})).join("\n");
        assert!(!quiet.contains("needed your OK"), "{quiet}");
    }

    /// A month — or a budget's spend — the node couldn't read says so,
    /// never as zeros.
    #[test]
    fn test_a_month_that_couldnt_be_read_is_never_shown_as_zero() {
        let card = json!({
            "name": "research-agent", "harness_label": "Claude Code", "id": "ag_x",
            "host": {"node": "laptop", "live": true},
            "charter": {"budget_usd": 20.0, "spent_usd": null, "ask_may_use": false},
            "month": {"month": "2026-11", "unavailable": "this month's numbers couldn't be read"},
        });
        let lines = super::card(&card).join("\n");
        assert!(
            lines.contains("2026-11: this month's numbers couldn't be read"),
            "{lines}"
        );
        assert!(
            lines.contains("budget: $20.00 this month (what it spent couldn't be read)"),
            "{lines}"
        );
        assert!(
            !lines.contains("$0.00") && !lines.contains("0 runs"),
            "{lines}"
        );
    }
}
