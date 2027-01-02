//! Acceptance checks and the recipe a task came from (v82, 0.5.102).
//!
//! A task's checks (`agent_tasks.checks`, a JSON list of `recipe::Check`)
//! are FROZEN when it is made: set once, by whoever makes it — a recipe, or
//! its standing order (`orders.checks`, copied into each run in the
//! transaction that makes the run) — and never changed afterwards, by its
//! run, a fix, or a peer's copy (the agents leg keeps the first it holds).
//! The results (`agent_tasks.check_results`) only ever fill in: each check
//! is answered once — by the host when the run ends (a file check), by the
//! owner on any node (an owner check) — and a peer's copy is merged with
//! this node's, answer by answer (`merge_results`), whichever row is newer.
//! A task's own report never counts as a check. The daemon runs them
//! (`agents/checks.rs`).

use anyhow::{anyhow, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{record_mutation, Actor, Store};
use crate::recipe::Check;
use crate::time::now_utc;

/// One check's answer. `passed` None = it couldn't be told (the note says
/// why — a file check on a run with no folder of its own here).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub index: usize,
    pub passed: Option<bool>,
    #[serde(default)]
    pub note: String,
    pub at: String,
    pub by: String,
}

/// What a task holds: the recipe it came from (`{id, title, digest}`), its
/// checks and their answers so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TaskChecks {
    pub recipe: Option<Value>,
    pub checks: Vec<Check>,
    pub results: Vec<CheckResult>,
}

impl TaskChecks {
    /// `passed` (every check answered yes), `failed` (any answered no),
    /// `waiting` (some not answered yet), `unknown` (answered, but some
    /// couldn't be told), or None when there are no checks.
    pub fn verdict(&self) -> Option<&'static str> {
        if self.checks.is_empty() {
            return None;
        }
        let answer = |i: usize| self.results.iter().find(|r| r.index == i);
        let mut unknown = false;
        let mut waiting = false;
        for i in 0..self.checks.len() {
            match answer(i).map(|r| r.passed) {
                Some(Some(false)) => return Some("failed"),
                Some(Some(true)) => {}
                Some(None) => unknown = true,
                None => waiting = true,
            }
        }
        Some(if waiting {
            "waiting"
        } else if unknown {
            "unknown"
        } else {
            "passed"
        })
    }
}

/// Two nodes' answers to one task's checks, merged: each check keeps the
/// first answer that tells (passed or not) — an answer that couldn't tell
/// gives way to one that can — so both copies settle on the same list
/// whichever row won.
pub fn merge_results(local: &[CheckResult], remote: &[CheckResult]) -> Vec<CheckResult> {
    let mut out: Vec<CheckResult> = local.to_vec();
    for r in remote {
        match out.iter_mut().find(|l| l.index == r.index) {
            None => out.push(r.clone()),
            Some(l) => {
                let better = match (l.passed, r.passed) {
                    (None, Some(_)) => true,
                    (Some(_), None) => false,
                    // the earlier answer stands; a tie — stamps have whole
                    // seconds, and one actor can answer on two nodes in one
                    // — goes by the whole answer, so both nodes pick the
                    // same one
                    _ => answer_key(r) < answer_key(l),
                };
                if better {
                    *l = r.clone();
                }
            }
        }
    }
    out.sort_by_key(|r| r.index);
    out
}

/// How two answers to one check are ordered: the earlier first, then by
/// everything else they hold — two different answers never compare equal.
fn answer_key(r: &CheckResult) -> (&str, &str, Option<bool>, &str) {
    (r.at.as_str(), r.by.as_str(), r.passed, r.note.as_str())
}

fn parse<T: serde::de::DeserializeOwned + Default>(raw: Option<String>) -> T {
    raw.and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default()
}

/// What a task holds of recipes and checks, read on a connection the
/// caller holds (so a read and the write it leads to are one transaction).
fn read_task_checks(conn: &rusqlite::Connection, task_id: &str) -> Result<TaskChecks> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT recipe, checks, check_results FROM agent_tasks WHERE id = ?1",
            params![task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (recipe, checks, results) = row.ok_or_else(|| anyhow!("no task {task_id}"))?;
    Ok(TaskChecks {
        recipe: recipe
            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
            .filter(|v| !v.is_null()),
        ..checks_of(checks, results)
    })
}

/// A task's checks and their answers, from its two columns.
pub(super) fn checks_of(checks: Option<String>, results: Option<String>) -> TaskChecks {
    TaskChecks {
        recipe: None,
        checks: parse(checks),
        results: parse(results),
    }
}

impl Store {
    /// What a task holds of recipes and checks (none for an older task).
    pub fn task_checks(&self, task_id: &str) -> Result<TaskChecks> {
        let conn = self.lock();
        read_task_checks(&conn, task_id)
    }

    /// Freeze a task's checks (and the recipe it came from) — once: a task
    /// that already holds checks keeps them.
    pub fn set_task_checks(
        &self,
        actor: &Actor,
        task_id: &str,
        recipe: Option<&Value>,
        checks: &[Check],
    ) -> Result<()> {
        let conn = self.lock();
        // stamped forward, as a change of the task's state: a peer that took
        // the task before its checks were set takes them on the next page
        // (and fills them in whatever the stamp — the agents leg)
        let changed = conn.execute(
            &format!(
                "UPDATE agent_tasks SET recipe = ?2, checks = ?3, updated_at = {}
                 WHERE id = ?1 AND checks IS NULL AND recipe IS NULL",
                super::agents::task_stamp_sql(4)
            ),
            params![
                task_id,
                recipe.map(|r| r.to_string()),
                serde_json::to_string(checks)?,
                now_utc(),
            ],
        )?;
        if changed == 0 {
            return Err(anyhow!("task {task_id} already holds its checks"));
        }
        record_mutation(
            &conn,
            actor,
            "agent_task_checks",
            &format!("{task_id}#checks"),
            &serde_json::json!({"recipe": recipe, "checks": checks}),
        )?;
        Ok(())
    }

    /// Answer one of a task's checks — once: a check that holds an answer
    /// that tells keeps it. Returns the checks as they now stand.
    pub fn answer_task_check(
        &self,
        actor: &Actor,
        task_id: &str,
        index: usize,
        passed: Option<bool>,
        note: &str,
    ) -> Result<TaskChecks> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut held = read_task_checks(&tx, task_id)?;
        if index >= held.checks.len() {
            return Err(anyhow!("task {task_id} has no check {index}"));
        }
        if held
            .results
            .iter()
            .any(|r| r.index == index && r.passed.is_some())
        {
            return Err(anyhow!("that check was answered already"));
        }
        let answer = CheckResult {
            index,
            passed,
            note: note.chars().take(500).collect(),
            at: now_utc(),
            by: actor.actor.clone(),
        };
        held.results = merge_results(&held.results, std::slice::from_ref(&answer));
        tx.execute(
            &format!(
                "UPDATE agent_tasks SET check_results = ?2, updated_at = {} WHERE id = ?1",
                super::agents::task_touch_sql(3)
            ),
            params![task_id, serde_json::to_string(&held.results)?, now_utc()],
        )?;
        record_mutation(
            &tx,
            actor,
            "agent_task_check",
            &format!("{task_id}#check{index}"),
            &serde_json::to_value(&answer)?,
        )?;
        tx.commit()?;
        Ok(held)
    }

    /// Give a standing order its recipe and checks (the owner's change,
    /// stamped past the row's own and journaled like an edit): each run made
    /// from now on carries them, frozen as they are when the run is made
    /// (`create_order_task`); runs made before keep their own.
    pub fn set_order_checks(
        &self,
        actor: &Actor,
        order_id: &str,
        recipe: Option<&Value>,
        checks: &[Check],
    ) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let held: Option<String> = tx
            .query_row(
                "SELECT updated_at FROM orders WHERE id = ?1",
                params![order_id],
                |r| r.get(0),
            )
            .optional()?;
        let held = held.ok_or_else(|| anyhow!("no such order"))?;
        let at = super::repair::stamp_after(&held);
        tx.execute(
            "UPDATE orders SET recipe = ?2, checks = ?3, updated_at = ?4 WHERE id = ?1",
            params![
                order_id,
                recipe.map(|r| r.to_string()),
                (!checks.is_empty())
                    .then(|| serde_json::to_string(checks))
                    .transpose()?,
                at,
            ],
        )?;
        super::journal_row(&tx, actor, "order", "orders", order_id, "update")?;
        record_mutation(
            &tx,
            actor,
            "order_checks",
            &format!("order_checks:{order_id}:{at}"),
            &serde_json::json!({"id": order_id, "recipe": recipe, "checks": checks}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Recent checks plus every finished task awaiting an owner answer.
    /// An older unanswered decision must not disappear behind recent runs.
    /// A task asked with the vault open shows only while the viewer's is.
    pub fn tasks_with_checks(&self, limit: usize) -> Result<Vec<String>> {
        let sensitive_ok = self.private_visible();
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id FROM agent_tasks
             WHERE checks IS NOT NULL AND checks != '[]' AND (?2 OR sensitive = 0)
             AND (id IN (SELECT id FROM agent_tasks
                         WHERE checks IS NOT NULL AND checks != '[]' AND (?2 OR sensitive = 0)
                         ORDER BY COALESCE(finished_at, updated_at) DESC LIMIT ?1)
                  OR (status = 'done' AND EXISTS (
                      SELECT 1 FROM json_each(agent_tasks.checks) c
                      WHERE json_extract(c.value, '$.kind') = 'owner'
                        AND NOT EXISTS (SELECT 1 FROM json_each(COALESCE(agent_tasks.check_results, '[]')) r
                                        WHERE json_extract(r.value, '$.index') = c.key))))
             ORDER BY COALESCE(finished_at, updated_at) DESC",
        )?;
        let rows = stmt.query_map(params![limit as i64, sensitive_ok], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<String>, _>>()?)
    }

    /// A standing order's checks, copied into every run it makes.
    pub fn order_checks(&self, order_id: &str) -> Result<(Option<Value>, Vec<Check>)> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT recipe, checks FROM orders WHERE id = ?1",
                params![order_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (recipe, checks) = row.ok_or_else(|| anyhow!("no order {order_id}"))?;
        Ok((
            recipe
                .and_then(|r| serde_json::from_str::<Value>(&r).ok())
                .filter(|v| !v.is_null()),
            parse(checks),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(index: usize, passed: Option<bool>, at: &str) -> CheckResult {
        CheckResult {
            index,
            passed,
            note: String::new(),
            at: at.into(),
            by: "owner".into(),
        }
    }

    #[test]
    fn test_old_owner_questions_stay_visible_without_revealing_private_tasks() {
        let store = Store::open_in_memory().unwrap();
        for (id, sensitive, at, results) in [
            ("old", 0, "2020-01-01T00:00:00Z", "[]"),
            ("private", 1, "2020-01-01T00:00:00Z", "[]"),
            (
                "answered",
                0,
                "2020-01-01T00:00:00Z",
                "[{\"index\":0,\"passed\":true}]",
            ),
            (
                "recent",
                0,
                "2026-12-30T00:00:00Z",
                "[{\"index\":0,\"passed\":true}]",
            ),
        ] {
            store
                .lock()
                .execute(
                    "INSERT INTO agent_tasks (id, request, brief, status, sensitive, created_at,
                 updated_at, finished_at, checks, check_results)
                 VALUES (?1, 'question', 'brief', 'done', ?2, ?3, ?3, ?3,
                 '[{\"kind\":\"owner\",\"question\":\"Accept?\"}]', ?4)",
                    params![id, sensitive, at, results],
                )
                .unwrap();
        }
        assert_eq!(store.tasks_with_checks(1).unwrap(), vec!["recent", "old"]);
        store.vault_unlock(5);
        assert!(store
            .tasks_with_checks(1)
            .unwrap()
            .contains(&"private".to_string()));
    }

    #[test]
    fn test_two_nodes_answers_settle_on_one_list() {
        let here = vec![answer(0, None, "2026-12-01T10:00:00Z")];
        let there = vec![
            answer(0, Some(true), "2026-12-01T10:05:00Z"),
            answer(1, Some(false), "2026-12-01T10:06:00Z"),
        ];
        let a = merge_results(&here, &there);
        let b = merge_results(&there, &here);
        assert_eq!(a, b, "the same list whichever side merges");
        assert_eq!(
            a[0].passed,
            Some(true),
            "an answer that tells beats one that can't"
        );
        // two answers that tell: the earlier stands
        let late = vec![answer(1, Some(true), "2026-12-01T11:00:00Z")];
        assert_eq!(merge_results(&a, &late)[1].passed, Some(false));
        assert_eq!(merge_results(&late, &a)[1].passed, Some(false));
        // one actor, one second, two nodes, two answers: both settle on one
        let yes = vec![answer(2, Some(true), "2026-12-01T12:00:00Z")];
        let no = vec![answer(2, Some(false), "2026-12-01T12:00:00Z")];
        assert_eq!(merge_results(&yes, &no), merge_results(&no, &yes));
    }

    #[test]
    fn test_a_verdict_reads_every_check() {
        let checks = vec![
            Check::File {
                path: "a.md".into(),
                any_age: false,
            },
            Check::Owner {
                question: "ok?".into(),
            },
        ];
        let with = |results: Vec<CheckResult>| TaskChecks {
            recipe: None,
            checks: checks.clone(),
            results,
        };
        assert_eq!(with(vec![]).verdict(), Some("waiting"));
        assert_eq!(
            with(vec![answer(0, Some(true), "t")]).verdict(),
            Some("waiting")
        );
        assert_eq!(
            with(vec![answer(0, Some(true), "t"), answer(1, Some(true), "t")]).verdict(),
            Some("passed")
        );
        assert_eq!(
            with(vec![answer(0, None, "t"), answer(1, Some(true), "t")]).verdict(),
            Some("unknown")
        );
        assert_eq!(
            with(vec![
                answer(0, Some(true), "t"),
                answer(1, Some(false), "t")
            ])
            .verdict(),
            Some("failed")
        );
        assert_eq!(TaskChecks::default().verdict(), None);
    }
}
