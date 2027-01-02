//! AN AGENT'S TASKS, A PAGE AT A TIME (daemon `agents/work.rs`): what it has
//! now, and what it did, the newest first.
//!
//! One statement reads a page, in the order of the index, and stops once the
//! page is full; one counts. Whether a run finished is read from what it said
//! (`run_end`), so both go through the rows and ask the same function.
//!
//! WITH THE VAULT SHUT a run that came of it is neither shown nor counted:
//! one born of a vault-open ask, one whose to-do was put in the vault since,
//! and one whose request a privacy rule matches (`hidden`) — left out before
//! the limit. What a run SAID is another question, `agent_runs_standing`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use rusqlite::Connection;
use serde_json::json;

use super::agent_log::{runs_put_away, says_done, TODO_RUNS};
use super::agents::{row_to_task, AgentTaskRow, TASK_COLS};
use super::checks::checks_of;
use super::privacy::{load_rules, rules_match_text, PrivacyRule};
use super::Store;

/// Why a run the owner said no to was cancelled (`agent_tasks.error`).
pub const DECLINED_WHY: &str = "you declined it";

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    Finished,
    /// It failed, says itself that it isn't done, or a check of it failed.
    Unfinished,
    /// Cancelled, by the owner or with its agent.
    Stopped,
    /// The owner, or their rules, said no: it never ran.
    Declined,
}

/// THE ONE READING of how a run ended; None while it hasn't. `checks`: its
/// checks' verdict.
pub fn run_end(
    status: &str,
    result: Option<&str>,
    error: Option<&str>,
    checks: Option<&str>,
) -> Option<RunEnd> {
    Some(match status {
        "done" if says_done(result) == Some(false) || checks == Some("failed") => {
            RunEnd::Unfinished
        }
        "done" => RunEnd::Finished,
        "failed" => RunEnd::Unfinished,
        "refused" => RunEnd::Declined,
        "cancelled" if error == Some(DECLINED_WHY) => RunEnd::Declined,
        "cancelled" => RunEnd::Stopped,
        _ => return None,
    })
}

/// Which of the tasks a page holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkState {
    /// What hasn't ended.
    Now,
    Finished,
    /// Whatever ended another way.
    Unfinished,
    All,
}

/// Where a page stopped: the end of its last task, and that task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkMark {
    pub finished: String,
    pub id: String,
}

#[derive(Debug, Default)]
pub struct WorkPage {
    /// What hasn't ended, what runs first: on the first page, when asked for.
    pub open: Vec<AgentTaskRow>,
    pub ended: Vec<AgentTaskRow>,
    /// Where the next page begins; None = this was the last.
    pub next: Option<WorkMark>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkCounts {
    pub now: usize,
    pub finished: usize,
    /// All the others: with `finished`, every one that ended.
    pub unfinished: usize,
}

/// The to-do a run was for: the owner's (`tk_…`), or one an agent made
/// (`ao_…`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTodo {
    pub id: String,
    pub words: String,
    /// In the vault now.
    pub private: bool,
    /// A program gave it, not the owner's own hand.
    pub by_program: bool,
}

/// The most open tasks one page lists; `WorkCounts::now` counts every one.
const OPEN_MOST: usize = 100;

/// What ended, newest first, in the order of its index. `?1` the agent or
/// NULL, `?2` with the vault's, `?3`/`?4` where the last page stopped.
fn ended_sql(one_agent: bool, after: bool) -> String {
    format!(
        "SELECT {TASK_COLS}, finished_at AS ended, checks, check_results
         FROM agent_tasks INDEXED BY {}
         WHERE {} AND finished_at IS NOT NULL
           AND status IN ('done', 'failed', 'cancelled', 'refused')
           AND (?2 OR sensitive = 0) {}
         ORDER BY finished_at DESC, id DESC",
        if one_agent {
            "idx_agent_tasks_agent"
        } else {
            "idx_agent_tasks_finished"
        },
        of_whom(one_agent),
        if after {
            "AND finished_at <= ?3 AND (finished_at < ?3 OR id < ?4)"
        } else {
            "AND ?3 IS NULL AND ?4 IS NULL"
        },
    )
}

/// One agent's, or every agent's: never what no agent was found for.
fn of_whom(one_agent: bool) -> &'static str {
    if one_agent {
        "agent_id = ?1"
    } else {
        "?1 IS NULL AND agent_id IS NOT NULL"
    }
}

/// What hasn't ended: what runs, then the newest. Arguments as above.
fn open_sql(one_agent: bool) -> String {
    format!(
        "SELECT {TASK_COLS} FROM agent_tasks INDEXED BY {}
         WHERE {} AND finished_at IS NULL AND status IN ('proposed', 'queued', 'running')
           AND (?2 OR sensitive = 0)
         ORDER BY status = 'running' DESC, created_at DESC, id DESC",
        if one_agent {
            "idx_agent_tasks_agent"
        } else {
            "idx_agent_tasks_status"
        },
        of_whom(one_agent),
    )
}

/// Every task, with no more of it than says where it is counted.
fn count_sql(one_agent: bool) -> String {
    format!(
        "SELECT id, status, finished_at IS NULL, CASE WHEN ?2 THEN '' ELSE request END,
                CASE WHEN status = 'done' THEN result END,
                CASE WHEN status = 'cancelled' THEN error END,
                checks, check_results
         FROM agent_tasks INDEXED BY idx_agent_tasks_agent
         WHERE {} AND (?2 OR sensitive = 0)",
        if one_agent {
            "agent_id = ?1"
        } else {
            "?1 IS NULL AND agent_id > ''"
        },
    )
}

/// What a viewer with the vault shut isn't told of, beside what is born of it.
struct Hidden {
    runs: BTreeSet<String>,
    rules: Vec<PrivacyRule>,
}

impl Hidden {
    fn load(conn: &Connection) -> Result<Self> {
        let mut runs = runs_put_away(conn)?;
        // given again before hand-overs named their earlier runs: only the
        // run's line says which to-do it was for
        let earlier: Vec<String> = conn
            .prepare(
                "SELECT task FROM agent_log WHERE task IS NOT NULL AND todo IN
                     (SELECT id FROM tasks WHERE scope = 'private' AND handoff IS NOT NULL)",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        runs.extend(earlier);
        Ok(Hidden {
            runs,
            rules: load_rules(conn)?,
        })
    }

    fn holds(&self, id: &str, request: &str) -> bool {
        self.runs.contains(id) || rules_match_text(&self.rules, request)
    }
}

fn end_of(r: &rusqlite::Row<'_>, task: &AgentTaskRow) -> rusqlite::Result<Option<RunEnd>> {
    let checks = checks_of(r.get("checks")?, r.get("check_results")?);
    Ok(run_end(
        &task.status,
        task.result.as_deref(),
        task.error.as_deref(),
        checks.verdict(),
    ))
}

impl Store {
    /// A page of an agent's tasks (None: every agent's), at most `limit` of
    /// those that ended. `open`: the viewer's vault is.
    pub fn agent_work(
        &self,
        agent: Option<&str>,
        which: WorkState,
        open: bool,
        after: Option<&WorkMark>,
        limit: usize,
    ) -> Result<WorkPage> {
        let conn = self.lock();
        let hidden = (!open).then(|| Hidden::load(&conn)).transpose()?;
        let shown = |t: &AgentTaskRow| !hidden.as_ref().is_some_and(|h| h.holds(&t.id, &t.request));
        let mut page = WorkPage::default();
        if after.is_none() && matches!(which, WorkState::Now | WorkState::All) {
            let mut stmt = conn.prepare(&open_sql(agent.is_some()))?;
            for task in stmt.query_map(rusqlite::params![agent, open], row_to_task)? {
                let task = task?;
                if shown(&task) {
                    page.open.push(task);
                    if page.open.len() == OPEN_MOST {
                        break;
                    }
                }
            }
        }
        if which == WorkState::Now {
            return Ok(page);
        }
        let mut stmt = conn.prepare(&ended_sql(agent.is_some(), after.is_some()))?;
        let mut rows = stmt.query(rusqlite::params![
            agent,
            open,
            after.map(|m| &m.finished),
            after.map(|m| &m.id)
        ])?;
        let mut last = None;
        while let Some(row) = rows.next()? {
            let task = row_to_task(row)?;
            let finished = end_of(row, &task)? == Some(RunEnd::Finished);
            let wanted = match which {
                WorkState::Finished => finished,
                WorkState::Unfinished => !finished,
                _ => true,
            };
            if !wanted || !shown(&task) {
                continue;
            }
            if page.ended.len() == limit {
                page.next = last;
                break;
            }
            last = Some(WorkMark {
                finished: row.get("ended")?,
                id: task.id.clone(),
            });
            page.ended.push(task);
        }
        Ok(page)
    }

    /// How many there are of each, by the same rules as `agent_work`.
    pub fn agent_work_counts(&self, agent: Option<&str>, open: bool) -> Result<WorkCounts> {
        let conn = self.lock();
        let hidden = (!open).then(|| Hidden::load(&conn)).transpose()?;
        let mut stmt = conn.prepare(&count_sql(agent.is_some()))?;
        let mut rows = stmt.query(rusqlite::params![agent, open])?;
        let mut counts = WorkCounts::default();
        while let Some(r) = rows.next()? {
            if let Some(hidden) = &hidden {
                if hidden.holds(&r.get::<_, String>(0)?, &r.get::<_, String>(3)?) {
                    continue;
                }
            }
            let (result, error): (Option<String>, Option<String>) = (r.get(4)?, r.get(5)?);
            let end = run_end(
                &r.get::<_, String>(1)?,
                result.as_deref(),
                error.as_deref(),
                checks_of(r.get(6)?, r.get(7)?).verdict(),
            );
            match (end, r.get::<_, bool>(2)?) {
                (None, true) => counts.now += 1,
                (Some(RunEnd::Finished), false) => counts.finished += 1,
                (Some(_), false) => counts.unfinished += 1,
                // ended with no time of it, or the other way round: on no page
                _ => {}
            }
        }
        Ok(counts)
    }

    /// Is this run kept from a viewer with the vault shut?
    pub fn agent_run_hidden(&self, task: &AgentTaskRow) -> Result<bool> {
        Ok(task.sensitive || Hidden::load(&self.lock())?.holds(&task.id, &task.request))
    }

    /// The to-do each of these runs was for, by run.
    pub fn agent_run_todos(&self, runs: &[&str]) -> Result<HashMap<String, RunTodo>> {
        let conn = self.lock();
        let ids = json!(runs).to_string();
        let mut out = HashMap::new();
        let named = format!(
            "SELECT job, id, words, sensitive != 0, 0 FROM agent_todos
             WHERE job IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT run, id, description, scope = 'private',
                    last AND json_extract(handoff, '$.via') IS NOT NULL
             FROM ({TODO_RUNS}) JOIN tasks ON id = todo
             WHERE run IN (SELECT value FROM json_each(?1))"
        );
        for sql in [
            named.as_str(),
            // one from before hand-overs named them all: what its own line
            // says (kept a while)
            "SELECT l.task, t.id, t.description, t.scope = 'private', 0
             FROM json_each(?1) j
             CROSS JOIN agent_log l ON l.id = 'al_' || j.value || '_end'
             JOIN tasks t ON t.id = l.todo",
        ] {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([&ids], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    RunTodo {
                        id: r.get(1)?,
                        words: r.get(2)?,
                        private: r.get(3)?,
                        by_program: r.get(4)?,
                    },
                ))
            })?;
            for row in rows {
                let (run, todo) = row?;
                out.entry(run).or_insert(todo);
            }
        }
        Ok(out)
    }

    /// Every run this to-do of the owner's was given for, as far as is known:
    /// what its hand-over names, and what lines say of it.
    pub fn runs_of_todo(&self, todo: &str) -> Result<Vec<String>> {
        self.lock()
            .prepare(&format!(
                "SELECT run FROM ({TODO_RUNS}) WHERE todo = ?1
                 UNION
                 SELECT task FROM agent_log WHERE todo = ?1 AND task IS NOT NULL
                 ORDER BY 1"
            ))?
            .query_map([todo], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// The life area of the owner's to-do each run was given for, by run,
    /// whoever asks: to decide with, never to show. What a hand-over names
    /// goes before what a line says; a run only its lines name (an older
    /// computer took the to-do back) is in here too.
    pub fn agent_run_areas(&self) -> Result<BTreeMap<String, String>> {
        self.lock()
            .prepare(&format!(
                "SELECT l.task, t.scope, 0 AS named
                 FROM agent_log l JOIN tasks t ON t.id = l.todo
                 WHERE l.task IS NOT NULL
                 UNION
                 SELECT run, scope, 1 FROM ({TODO_RUNS}) JOIN tasks ON id = todo
                 ORDER BY named"
            ))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Actor, AgentIn};

    fn agent(s: &Store, name: &str) -> String {
        let new = AgentIn {
            name: name.into(),
            harness: "claude_code".into(),
            config: json!({"command": "claude", "cwd": "/tmp"}),
            enabled: Some(true),
        };
        s.save_agent(&Actor::new("human:test"), None, &new)
            .unwrap()
            .id
    }

    /// `n` runs of an agent that ended, one a minute, made in one statement:
    /// of every ten one is the vault's, one failed, one says NOT DONE, one
    /// was stopped. Each says a lot.
    fn ran(s: &Store, agent: &str, name: &str, n: usize) {
        s.lock()
            .execute(
                "WITH RECURSIVE i(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM i WHERE n + 1 < ?3)
                 INSERT INTO agent_tasks
                     (id, agent_id, request, brief, status, sensitive, result, error,
                      created_at, updated_at, started_at, finished_at)
                 SELECT printf('at_%s_%05d', ?2, n), ?1, 'count the boats ' || n, 'b',
                     CASE n % 10 WHEN 1 THEN 'failed' WHEN 3 THEN 'cancelled' ELSE 'done' END,
                     n % 10 = 0,
                     CASE n % 10 WHEN 2 THEN 'NOT DONE. The gate is shut.'
                         ELSE 'DONE. ' || hex(zeroblob(1500)) END,
                     NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', NULL,
                     strftime('%Y-%m-%dT%H:%M:%SZ', '2026-01-01', (n / 3) || ' minutes')
                 FROM i",
                rusqlite::params![agent, name, n as i64],
            )
            .unwrap();
    }

    fn plan(s: &Store, sql: &str) -> Vec<String> {
        let conn = s.lock();
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args = vec!["x"; stmt.parameter_count()];
        stmt.query_map(rusqlite::params_from_iter(args), |r| r.get(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    }

    /// A PAGE COMES FROM THE INDEX, newest first, and ends where it is full;
    /// page after page gives every task once, those of one second too; and
    /// nothing of the vault is shown or counted while it is shut.
    #[test]
    fn test_a_page_of_thousands_comes_from_the_index_newest_first() {
        let s = Store::open_in_memory().unwrap();
        let (scout, other) = (agent(&s, "Scout"), agent(&s, "Marketing lead"));
        ran(&s, &scout, "a", 4000);
        ran(&s, &other, "b", 2000);
        for one in [true, false] {
            for after in [true, false] {
                let steps = plan(&s, &ended_sql(one, after));
                let index = if one {
                    "SEARCH agent_tasks USING INDEX idx_agent_tasks_agent (agent_id=? AND finished_at"
                } else {
                    "SEARCH agent_tasks USING INDEX idx_agent_tasks_finished (finished_at"
                };
                assert!(steps[0].starts_with(index), "{steps:?}");
                // only tasks that ended in one second are put in order
                assert!(
                    steps[1..]
                        .iter()
                        .all(|s| s.contains("LAST TERM OF ORDER BY")),
                    "{steps:?}"
                );
            }
            assert!(plan(&s, &open_sql(one))[0].starts_with("SEARCH"));
            assert!(plan(&s, &count_sql(one))[0].starts_with("SEARCH"));
        }

        let counts = s.agent_work_counts(Some(&scout), false).unwrap();
        assert_eq!((counts.finished, counts.unfinished), (2400, 1200));
        let all = s.agent_work_counts(Some(&scout), true).unwrap();
        assert_eq!((all.finished, all.unfinished), (2800, 1200));
        assert_eq!(s.agent_work_counts(None, false).unwrap().finished, 3600);

        for (which, open, many) in [
            (WorkState::All, false, 3600),
            (WorkState::All, true, 4000),
            (WorkState::Finished, false, 2400),
            (WorkState::Unfinished, false, 1200),
        ] {
            let (mut seen, mut after) = (Vec::new(), None);
            loop {
                let page = s
                    .agent_work(Some(&scout), which, open, after.as_ref(), 97)
                    .unwrap();
                assert!(page.ended.iter().all(|t| open || !t.sensitive));
                seen.extend(page.ended.into_iter().map(|t| t.id));
                match page.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
            assert_eq!(seen.len(), many, "{which:?}");
            // ids go up with the time here, so newest first is this order
            assert!(seen.windows(2).all(|w| w[0] > w[1]), "{which:?}");
        }
        let first = s.agent_work(None, WorkState::All, false, None, 5).unwrap();
        assert_eq!(first.ended.len(), 5);
        assert!(first.ended.iter().all(|t| t.id.starts_with("at_a_")));
        assert_eq!(first.next.unwrap().id, first.ended[4].id);
    }

    /// EVERY RUN OF A TO-DO GOES WHERE THE TO-DO GOES, those of the times it
    /// was given before too. A hand-over nobody can read names none.
    #[test]
    fn test_every_run_of_a_to_do_goes_where_it_goes() {
        let s = Store::open_in_memory().unwrap();
        let scout = agent(&s, "Scout");
        ran(&s, &scout, "a", 20);
        let me = Actor::new("human:test");
        let todo = |what: &str| {
            (s.add_task(
                &me,
                "plain",
                what,
                None,
                None,
                "one-time",
                "work",
                None,
                None,
                &[],
            ))
            .unwrap()
        };
        let (boats, odd) = (todo("count the boats"), todo("count the gulls"));
        let [first, second, last, none] = [4, 5, 6, 7].map(|n| format!("at_a_{n:05}"));
        let given =
            json!({"to": scout, "via": "a program", "job": last, "earlier": [first, second]});
        s.set_task_handoff(&me, &boats, &given).unwrap();
        // one its hand-over doesn't name (an older computer took the to-do
        // back); what a line says of one that is named counts for nothing
        let dropped = "at_a_00008".to_string();
        let line = "INSERT INTO agent_log (id, at, agent, task, todo, moment, updated_at)
                    VALUES ('al_' || ?1 || '_end', '2026-01-01T00:00:00Z', ?2, ?1, ?3,
                            'finished', '2026-01-01T00:00:00Z')";
        for (run, todo) in [(&dropped, &boats), (&last, &odd)] {
            s.lock().execute(line, [run, &scout, todo]).unwrap();
        }
        for bad in [
            json!({"job": 5, "earlier": [{"a": none}, 6, null]}).to_string(),
            json!({"earlier": none}).to_string(),
            "not json".into(),
        ] {
            let sql = "UPDATE tasks SET handoff = ?1 WHERE id = ?2";
            s.lock().execute(sql, [&bad, &odd]).unwrap();
            assert_eq!(s.agent_run_areas().unwrap().len(), 4, "{bad}");
        }
        assert_eq!(
            s.runs_of_todo(&boats).unwrap(),
            [&first, &second, &last, &dropped].map(String::clone)
        );
        let runs = [&first, &second, &last, &dropped, &none].map(String::as_str);
        let named = s.agent_run_todos(&runs).unwrap();
        for run in [&first, &second, &last, &dropped] {
            let of = &named[run];
            assert_eq!((&of.id, of.private), (&boats, false));
            assert_eq!(
                of.by_program,
                *run == last,
                "who asked for those before isn't kept"
            );
        }
        assert!(!named.contains_key(&none));

        let finished = || {
            (
                s.agent_work_counts(Some(&scout), false).unwrap().finished,
                (s.agent_work(Some(&scout), WorkState::Finished, false, None, 50))
                    .unwrap()
                    .ended
                    .into_iter()
                    .map(|t| t.id)
                    .collect::<BTreeSet<_>>(),
            )
        };
        let before = finished();
        assert!([&first, &second, &last, &dropped]
            .iter()
            .all(|r| before.1.contains(*r)));
        let away = "UPDATE tasks SET scope = 'private' WHERE id = ?1";
        s.lock().execute(away, [&boats]).unwrap();
        let after = finished();
        assert_eq!(after.0, before.0 - 4);
        assert!(after.1.contains(&none));
        assert!(![&first, &second, &last, &dropped]
            .iter()
            .any(|r| after.1.contains(*r)));
        assert!(s
            .agent_run_areas()
            .unwrap()
            .values()
            .all(|a| a == "private"));
    }

    /// How a run ended is read from what it says and its checks, not from
    /// its status alone.
    #[test]
    fn test_a_run_finished_only_when_it_says_so_and_its_checks_hold() {
        let end = |status, result, error, checks| run_end(status, result, error, checks);
        assert_eq!(
            end("done", Some("DONE."), None, None),
            Some(RunEnd::Finished)
        );
        assert_eq!(
            end("done", None, None, Some("waiting")),
            Some(RunEnd::Finished)
        );
        for unfinished in [
            end("done", Some("**NOT DONE**: no"), None, None),
            end("done", Some("DONE."), None, Some("failed")),
            end("failed", Some("DONE."), Some("it crashed"), None),
        ] {
            assert_eq!(unfinished, Some(RunEnd::Unfinished));
        }
        assert_eq!(
            end("cancelled", None, Some("cancelled by you"), None),
            Some(RunEnd::Stopped)
        );
        assert_eq!(
            end("cancelled", None, Some(DECLINED_WHY), None),
            Some(RunEnd::Declined)
        );
        assert_eq!(end("refused", None, None, None), Some(RunEnd::Declined));
        assert_eq!(end("running", None, None, None), None);
    }
}
