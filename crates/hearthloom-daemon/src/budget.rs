//! The monthly AI-spend budget (☰ → Spend). The user names a dollar
//! figure for the calendar month (UTC, like every day on the Spend page);
//! the consolidation cycle prices the month's ledger rows from BOTH nodes
//! and raises one notification at 80% and one at 100%.
//!
//! Nothing here stops a call — it is an alert, not a cap. The figure is
//! an estimate from the price table; a model with no price on file adds
//! nothing to it.
//!
//! Sync: the budget rides the operational mirror (`llm_budget`, LWW by
//! its own stamp — the profile-card pattern), so it follows this node to
//! the always-on peer. Which thresholds were already announced is
//! node-local on purpose: the two nodes raise the same notification
//! (same origin + dedupe key) and the notification exchange merges them.
//!
//! Vault: the alert says a threshold was crossed and what the budget is,
//! never the amount spent — the breakdown stays behind the vault on the
//! Spend page.

use anyhow::Result;
use chrono::{Datelike, NaiveDate, Utc};
use hearthloom_core::provider::{usage_cost_usd, Usage};
use hearthloom_core::store::Actor;

use crate::AppState;

pub const KEY: &str = "llm.budget.monthly_usd";
pub const KEY_STAMP: &str = "llm.budget.updated_at";
/// `<YYYY-MM>:<level>` — the highest threshold announced this month.
const KEY_ALERTED: &str = "llm.budget.alerted";

const LEVELS: [u8; 2] = [100, 80];

/// The budget in dollars, if one is set.
pub fn current(state: &AppState) -> Option<f64> {
    state
        .store
        .consolidation_state(KEY)
        .ok()
        .flatten()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|b| b.is_finite() && *b > 0.0)
}

/// Set (or clear, with None) the budget on this node.
pub fn set(state: &AppState, budget: Option<f64>) -> Result<()> {
    let value = budget.map(|b| format!("{b:.2}")).unwrap_or_default();
    store(state, &value, &hearthloom_core::time::now_utc())
}

/// Take the other node's budget if it is newer than ours. Returns
/// whether it was adopted.
pub fn adopt(state: &AppState, value: &str, stamp: &str) -> Result<bool> {
    let ours = state
        .store
        .consolidation_state(KEY_STAMP)?
        .unwrap_or_default();
    if stamp <= ours.as_str() {
        return Ok(false);
    }
    store(state, value, stamp)?;
    Ok(true)
}

/// A changed budget is measured afresh: thresholds already announced
/// against the old figure say nothing about the new one.
fn store(state: &AppState, value: &str, stamp: &str) -> Result<()> {
    state.store.set_consolidation_state(KEY, value)?;
    state.store.set_consolidation_state(KEY_STAMP, stamp)?;
    state.store.set_consolidation_state(KEY_ALERTED, "")?;
    Ok(())
}

/// `[first day of this month, first day of the next)`, as ISO days — the
/// month every budget and the roster's per-agent numbers count (UTC).
pub(crate) fn month_bounds(today: NaiveDate) -> (String, String) {
    let start = today.with_day(1).unwrap_or(today);
    let next = if start.month() == 12 {
        NaiveDate::from_ymd_opt(start.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(start.year(), start.month() + 1, 1)
    }
    .unwrap_or(start);
    (
        start.format("%Y-%m-%d").to_string(),
        next.format("%Y-%m-%d").to_string(),
    )
}

/// The highest threshold `spent` has reached, if any.
fn level_reached(spent: f64, budget: f64) -> Option<u8> {
    LEVELS
        .into_iter()
        .find(|level| spent >= budget * f64::from(*level) / 100.0)
}

/// Is `level` news this month, given what was last announced?
fn is_news(month: &str, level: u8, alerted: &str) -> bool {
    match alerted.split_once(':') {
        Some((m, l)) if m == month => l.parse::<u8>().is_ok_and(|done| level > done),
        _ => true,
    }
}

/// This month's estimated spend across every node, from the ledger.
fn month_spend(state: &AppState, today: NaiveDate) -> Result<f64> {
    let (from, to) = month_bounds(today);
    Ok(state
        .store
        .llm_usage_totals(&from, &to)?
        .iter()
        .filter_map(|(model, usage)| {
            crate::http::priced(&state.home, model).map(|p| usage_cost_usd(&p, usage))
        })
        .sum())
}

/// Compare this month's spend with the budget and announce a newly
/// crossed threshold, once. Cheap (one grouped query); runs every
/// consolidation cycle and right after the budget changes.
pub fn check(state: &AppState) -> Result<Option<u8>> {
    let Some(budget) = current(state) else {
        return Ok(None);
    };
    let today = Utc::now().date_naive();
    let month = today.format("%Y-%m").to_string();
    let Some(level) = level_reached(month_spend(state, today)?, budget) else {
        return Ok(None);
    };
    let alerted = state
        .store
        .consolidation_state(KEY_ALERTED)?
        .unwrap_or_default();
    if !is_news(&month, level, &alerted) {
        return Ok(None);
    }
    let (title, severity) = if level >= 100 {
        ("AI spending has reached this month's budget", "warn")
    } else {
        ("AI spending has reached 80% of this month's budget", "info")
    };
    let body = format!(
        "Your budget for {} is ${budget:.2}, counted across both nodes from the price table. \
         Nothing is switched off — this is a heads-up. The breakdown is on the Spend page \
         (unlock the vault to see it).",
        today.format("%B"),
    );
    state.store.notify(
        &Actor::new("system:daemon"),
        "system:daemon",
        severity,
        title,
        &body,
        Some(("#/spend", Some("open Spend"))),
        Some(&format!("llm-budget:{month}:{level}")),
    )?;
    state
        .store
        .set_consolidation_state(KEY_ALERTED, &format!("{month}:{level}"))?;
    crate::bus::touch(state, "notification.created");
    Ok(Some(level))
}

/* ————— each agent's own budget (its charter, v75) —————
The same alert for one agent's runs: its charter names a monthly figure,
the cycle prices the month's ledger rows for that agent's tasks (every
node) and raises one notification at 80% and one at 100%, never stating
the amount spent. A run on a Claude subscription records its tokens at no
cost (`subscription:<model>`, $0 on the Spend page and in the node's own
budget above, which keeps counting what is billed); for the AGENT's budget
it counts at what the same tokens would cost through the API — the price
table's figure for that model (`agent_spend`): an estimate, from what the
run itself reported, never from any account or endpoint. Which thresholds
were announced is node-local (same dedupe key on every node). With the
charter's "pause new tasks at 100%" on — off by default — its queued tasks
wait (`agent_paused`) until the budget is raised or the month turns; a task
already running finishes. */

/// `<YYYY-MM>@<budget>:<level>` per agent: the highest threshold announced
/// this month against this figure (a new figure is measured afresh).
fn agent_alerted_key(agent_id: &str) -> String {
    format!("agent.budget.alerted.{agent_id}")
}

/// One agent's spend this month, as its budget counts it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AgentSpend {
    /// Everything its budget counts: API-billed runs at their price, and
    /// subscription runs at their API-equivalent cost.
    pub total: f64,
    /// The part that is subscription runs' API-equivalent cost — an
    /// estimate ("estimated (subscription)" on the Agents page).
    pub subscription: f64,
}

/// The model a ledger row names, without the subscription mark, when it is
/// a subscription run's (`subscription:<model>`).
fn subscription_model(model: &str) -> Option<&str> {
    let prefix = hearthloom_core::provider::SUBSCRIPTION_MODEL_PREFIX;
    model
        .get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &model[prefix.len()..])
}

/// This month's spend on one agent's runs, every node: each model's tokens
/// at its price; a subscription run's at the API price of the model it ran
/// (the same tokens, the same table — config overrides first, then
/// `pricing_for`). A model with no price on file adds nothing.
pub fn agent_spend(state: &AppState, agent_id: &str, today: NaiveDate) -> Result<AgentSpend> {
    let (from, to) = month_bounds(today);
    let mut spend = AgentSpend::default();
    for (model, usage) in state.store.agent_usage_totals(agent_id, &from, &to)? {
        let Some(cost) = run_price(state, &model, &usage) else {
            continue;
        };
        spend.total += cost;
        if subscription_model(&model).is_some() {
            spend.subscription += cost;
        }
    }
    Ok(spend)
}

/// What an agent's tokens on one model come to (`agent_spend`); None when the
/// model has no price on file.
fn run_price(state: &AppState, model: &str, usage: &Usage) -> Option<f64> {
    let of = subscription_model(model).unwrap_or(model);
    crate::http::priced(&state.home, of).map(|p| usage_cost_usd(&p, usage))
}

/// WHAT ONE RUN COST, priced as its agent's budget is: `usd` null when nothing
/// was recorded of it or no model it used has a price, `unknown` when that is
/// so of any part, `estimated` when any was a subscription's. The vault open.
pub fn run_cost(state: &AppState, task_id: &str) -> Result<serde_json::Value> {
    let rows = state.store.llm_usage_for_ref(task_id)?;
    let (mut usd, mut estimated) = (None, false);
    let mut unknown = rows.is_empty();
    let mut models: Vec<String> = Vec::new();
    for row in &rows {
        let model = row["model"].as_str().unwrap_or("");
        let n = |key: &str| row[key].as_i64().unwrap_or(0);
        let usage = Usage {
            input_tokens: n("input_tokens"),
            output_tokens: n("output_tokens"),
            cache_creation_tokens: n("cache_creation_tokens"),
            cache_read_tokens: n("cache_read_tokens"),
        };
        match run_price(state, model, &usage) {
            Some(cost) => *usd.get_or_insert(0.0) += cost,
            None => unknown = true,
        }
        estimated |= subscription_model(model).is_some();
        let name = subscription_model(model).unwrap_or(model).to_string();
        if !models.contains(&name) {
            models.push(name);
        }
    }
    Ok(serde_json::json!({
        "usd": usd, "estimated": estimated, "models": models, "unknown": unknown,
    }))
}

/// This month's estimated spend on one agent's runs, every node, as its
/// budget counts it (`agent_spend`).
pub fn agent_month_spend(state: &AppState, agent_id: &str, today: NaiveDate) -> Result<f64> {
    Ok(agent_spend(state, agent_id, today)?.total)
}

/// Every agent's budget against its month: announce a newly crossed
/// threshold, once. Returns (agent id, level) for each announced.
pub fn check_agents(state: &AppState) -> Result<Vec<(String, u8)>> {
    let today = Utc::now().date_naive();
    let mut announced = Vec::new();
    for (agent, _) in crate::agents::all_agents(state) {
        let Some(budget) = state
            .store
            .agent_charter(&agent.id)
            .ok()
            .and_then(|c| c.budget_usd)
        else {
            continue;
        };
        let Some(level) = level_reached(agent_month_spend(state, &agent.id, today)?, budget) else {
            continue;
        };
        let month = format!("{}@{budget:.2}", today.format("%Y-%m"));
        let alerted = state
            .store
            .consolidation_state(&agent_alerted_key(&agent.id))?
            .unwrap_or_default();
        if !is_news(&month, level, &alerted) {
            continue;
        }
        let pauses = state
            .store
            .agent_charter(&agent.id)
            .is_ok_and(|c| c.pause_at_budget);
        let (title, severity) = if level >= 100 {
            (
                format!("{} has used its monthly budget", agent.name),
                "warn",
            )
        } else {
            (
                format!("{} has reached 80% of its monthly budget", agent.name),
                "info",
            )
        };
        let body = format!(
            "Its budget for {} is ${budget:.2}, counted across your nodes from the price table \
             (runs on a Claude subscription count at what the same tokens would cost through \
             the API — an estimate). {}",
            today.format("%B"),
            if level >= 100 && pauses {
                "Its new tasks wait until you raise the budget or the month turns."
            } else {
                "Nothing is switched off — this is a heads-up."
            }
        );
        state.store.notify(
            &Actor::new("system:daemon"),
            "system:daemon",
            severity,
            &title,
            &body,
            Some(("#/agents", Some("open Agents"))),
            Some(&format!(
                "agent-budget:{}:{}:{level}",
                agent.id,
                today.format("%Y-%m")
            )),
        )?;
        state
            .store
            .set_consolidation_state(&agent_alerted_key(&agent.id), &format!("{month}:{level}"))?;
        crate::bus::touch(state, "notification.created");
        announced.push((agent.id.clone(), level));
    }
    Ok(announced)
}

/// Why this agent's new tasks wait, when its charter pauses them at its
/// budget and the budget is used; None otherwise (and when the spend
/// can't be read: the alert, not this, is the budget's main voice).
pub fn agent_paused(state: &AppState, agent: &hearthloom_core::store::AgentRow) -> Option<String> {
    let charter = state.store.agent_charter(&agent.id).ok()?;
    let budget = charter.budget_usd.filter(|_| charter.pause_at_budget)?;
    let spent = agent_month_spend(state, &agent.id, Utc::now().date_naive()).ok()?;
    (level_reached(spent, budget) == Some(100)).then(|| {
        format!(
            "waiting: {} has used its monthly budget (${budget:.2}) and its charter pauses new \
             tasks there — raise the budget on the Agents page, or it starts next month",
            agent.name
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thresholds_and_once_per_month() {
        assert_eq!(level_reached(39.99, 50.0), None);
        assert_eq!(level_reached(40.0, 50.0), Some(80));
        assert_eq!(level_reached(49.99, 50.0), Some(80));
        assert_eq!(level_reached(50.0, 50.0), Some(100));
        assert_eq!(level_reached(900.0, 50.0), Some(100));

        assert!(is_news("2026-10", 80, ""));
        assert!(!is_news("2026-10", 80, "2026-10:80"));
        assert!(is_news("2026-10", 100, "2026-10:80"));
        assert!(
            !is_news("2026-10", 80, "2026-10:100"),
            "never steps back down"
        );
        assert!(
            is_news("2026-11", 80, "2026-10:100"),
            "a new month starts over"
        );
        assert!(is_news("2026-10", 80, "garbage"));
    }

    // (A runtime, because announcing touches the push bus.)
    #[tokio::test]
    async fn test_check_announces_each_threshold_once() {
        use hearthloom_core::provider::Usage;
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        // Opus input is $5 per million tokens: 8M tokens = $40.
        let spend = |millions: i64| {
            let usage = Usage {
                input_tokens: millions * 1_000_000,
                ..Default::default()
            };
            state
                .store
                .record_llm_usage(
                    "cloud",
                    "extraction",
                    None,
                    "anthropic",
                    "claude-opus-4-8",
                    "high",
                    &usage,
                    1,
                    "ok",
                )
                .unwrap();
        };
        let alerts = || state.store.notifications(false, 50).unwrap().len();

        spend(8);
        assert_eq!(check(&state).unwrap(), None, "no budget, no alert");
        set(&state, Some(50.0)).unwrap();
        assert_eq!(current(&state), Some(50.0));
        assert_eq!(check(&state).unwrap(), Some(80));
        assert_eq!(check(&state).unwrap(), None, "said once");
        // Free on-machine runs and unpriced models add nothing.
        state
            .store
            .record_local_model_run("local", "embed_backfill", "all-MiniLM-L6-v2", 9_000_000, 5)
            .unwrap();
        let big = Usage {
            input_tokens: 900_000_000,
            ..Default::default()
        };
        state
            .store
            .record_llm_usage(
                "local",
                "ask",
                None,
                "custom",
                "qwen-unpriced",
                "low",
                &big,
                1,
                "ok",
            )
            .unwrap();
        assert_eq!(check(&state).unwrap(), None);
        spend(2);
        assert_eq!(check(&state).unwrap(), Some(100));
        assert_eq!(check(&state).unwrap(), None);
        assert_eq!(alerts(), 2);

        // A new figure is measured afresh; a cleared one is silent.
        set(&state, Some(60.0)).unwrap();
        assert_eq!(check(&state).unwrap(), Some(80));
        set(&state, None).unwrap();
        assert_eq!((current(&state), check(&state).unwrap()), (None, None));

        // The other node's budget wins only when it is the newer word.
        assert!(!adopt(&state, "75.00", "2000-01-01T00:00:00Z").unwrap());
        assert_eq!(current(&state), None);
        assert!(adopt(&state, "75.00", "2999-01-01T00:00:00Z").unwrap());
        assert_eq!(current(&state), Some(75.0));
    }

    #[test]
    fn test_month_bounds_roll_over_the_year() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        assert_eq!(
            month_bounds(d(2026, 10, 7)),
            ("2026-10-01".into(), "2026-11-01".into())
        );
        assert_eq!(
            month_bounds(d(2026, 12, 31)),
            ("2026-12-01".into(), "2027-01-01".into())
        );
    }
}
