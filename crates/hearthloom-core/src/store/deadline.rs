//! A QUERY DEADLINE: work that has a time limit (an Ask lookup, an MCP
//! tool call) sets one for its thread (`enter_query_deadline`), and the
//! statements that can run long — the full-text search, the guarded raw
//! SQL — run `bounded`: SQLite's progress handler stops the statement once
//! the deadline passes, so the store lock comes free when the limit says,
//! not when the query would have finished. Without it, a timed-out lookup
//! kept running on its blocking thread and held the lock (an MCP ask's
//! search ran 89 s on a hosted node, past its 45 s limit, 2026-12-30), and
//! every request that waited on the lock inline waited with it.
//!
//! The handler is installed ONLY around a bounded statement and removed
//! before the caller's next statement — never for the connection as a
//! whole: a cleanup statement (dropping the raw-SQL shadow views, a
//! rollback) must never be cut off, or it would leave its state on the one
//! connection every request shares. Work with no deadline runs as before.

use std::cell::Cell;
use std::time::Instant;

use anyhow::Result;
use rusqlite::Connection;

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// How many SQLite VM steps between two looks at the clock: frequent
/// enough to stop within milliseconds, rare enough to cost nothing.
const STEPS_BETWEEN_LOOKS: i32 = 1000;

/// What a statement stopped by its deadline reports.
pub const DEADLINE_PASSED: &str = "the query ran past its time limit";

/// The deadline of this thread's work, kept until dropped (the one set
/// before comes back then). A deadline set inside another keeps the
/// earlier of the two.
#[must_use = "the deadline lasts only while this guard lives"]
pub struct QueryDeadline {
    previous: Option<Instant>,
}

impl Drop for QueryDeadline {
    fn drop(&mut self) {
        DEADLINE.with(|d| d.set(self.previous));
    }
}

/// Bound this thread's long statements by `at` until the guard drops.
pub fn enter_query_deadline(at: Instant) -> QueryDeadline {
    let previous = DEADLINE.with(|d| d.get());
    let at = previous.map_or(at, |p| p.min(at));
    DEADLINE.with(|d| d.set(Some(at)));
    QueryDeadline { previous }
}

/// Did this error come from a statement its deadline stopped?
pub fn interrupted_by_deadline(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.to_string() == DEADLINE_PASSED
            || matches!(
                cause.downcast_ref::<rusqlite::Error>(),
                Some(rusqlite::Error::SqliteFailure(f, _))
                    if f.code == rusqlite::ErrorCode::OperationInterrupted
            )
    })
}

/// Run `work` (statements that can run long) under this thread's deadline,
/// if it has one: past it, the statement running stops with SQLite's
/// interrupt, and work not yet begun doesn't begin. The handler is gone
/// again when this returns, whatever `work` did (a panic included).
pub(crate) fn bounded<T>(
    conn: &mut Connection,
    work: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    let Some(at) = DEADLINE.with(|d| d.get()) else {
        return work(conn);
    };
    if Instant::now() >= at {
        return Err(anyhow::anyhow!(DEADLINE_PASSED));
    }
    conn.progress_handler(STEPS_BETWEEN_LOOKS, Some(move || Instant::now() >= at))?;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(conn)));
    // off again before anything else runs on this connection
    let removed = conn.progress_handler(0, None::<fn() -> bool>);
    match outcome {
        Ok(result) => {
            removed?;
            result
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use std::time::Duration;

    /// Counts far enough to take minutes, unless stopped.
    const ENDLESS: &str = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c)
                           SELECT count(*) FROM (SELECT x FROM c LIMIT 10000000000)";

    fn count(conn: &Connection, sql: &str) -> Result<i64> {
        Ok(conn.query_row(sql, [], |r| r.get(0))?)
    }

    /// A bounded statement stops at its thread's deadline, reports it as
    /// such, and leaves the connection as it was: the next statement — a
    /// cleanup, another request's — runs to its end.
    #[test]
    fn test_a_bounded_statement_stops_at_its_deadline() {
        let store = Store::open_in_memory().unwrap();
        let started = Instant::now();
        let err = {
            let _deadline = enter_query_deadline(Instant::now() + Duration::from_millis(100));
            let mut conn = store.lock();
            bounded(&mut conn, |conn| count(conn, ENDLESS)).unwrap_err()
        };
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(interrupted_by_deadline(&err), "{err:#}");
        // the handler is gone: a statement after it runs whole, even past
        // the deadline on the same thread
        let _deadline = enter_query_deadline(Instant::now() - Duration::from_secs(1));
        let conn = store.lock();
        let n = count(
            &conn,
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 200000)
             SELECT count(*) FROM c",
        )
        .unwrap();
        assert_eq!(n, 200000);
    }

    /// Past its deadline, bounded work doesn't start; with none it runs
    /// unbounded; a deadline set inside another keeps the earlier one, and
    /// the outer one comes back when the inner guard drops.
    #[test]
    fn test_deadlines_nest_and_unset_work_is_unbounded() {
        let store = Store::open_in_memory().unwrap();
        let mut conn = store.lock();
        assert_eq!(bounded(&mut conn, |c| count(c, "SELECT 7")).unwrap(), 7);
        let soon = Instant::now() + Duration::from_secs(600);
        let outer = enter_query_deadline(soon);
        {
            let _inner = enter_query_deadline(Instant::now() + Duration::from_secs(3600));
            assert_eq!(DEADLINE.with(|d| d.get()), Some(soon));
            let _past = enter_query_deadline(Instant::now() - Duration::from_secs(1));
            let err = bounded(&mut conn, |c| count(c, "SELECT 1")).unwrap_err();
            assert!(interrupted_by_deadline(&err));
        }
        assert_eq!(DEADLINE.with(|d| d.get()), Some(soon));
        drop(outer);
        assert_eq!(DEADLINE.with(|d| d.get()), None);
    }

    /// Another thread's deadline never touches this thread's statements.
    #[test]
    fn test_a_deadline_is_its_threads_own() {
        let _deadline = enter_query_deadline(Instant::now() - Duration::from_secs(1));
        let store = std::sync::Arc::new(Store::open_in_memory().unwrap());
        let other = store.clone();
        let n = std::thread::spawn(move || {
            let mut conn = other.lock();
            bounded(&mut conn, |c| count(c, "SELECT 3"))
        })
        .join()
        .unwrap()
        .unwrap();
        assert_eq!(n, 3);
    }
}
