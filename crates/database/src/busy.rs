//! Cross-process write-lock admission for every database writer.
//!
//! Turso takes the cross-process write lock with a single non-blocking fcntl
//! try, so `busy_timeout` never converts a contended `BEGIN IMMEDIATE` into
//! waiting — the collision surfaces as `Busy`/`BusySnapshot`. All write paths
//! funnel through this module so contended writers queue with bounded backoff
//! instead of failing, while in-process writers stay serialized by the pool's
//! single write lane.

use std::future::Future;
use std::time::Duration;

use anyhow::{Context, Result};
use turso::transaction::{Transaction, TransactionBehavior};
use turso::Connection;

/// First backoff after a contended `BEGIN IMMEDIATE`, in milliseconds.
const RETRY_BACKOFF_START_MS: u64 = 2;
/// Backoff ceiling between begin retries, in milliseconds.
const RETRY_BACKOFF_MAX_MS: u64 = 1_000;
/// Total wall-clock budget for begin retries before surfacing the error.
const RETRY_BUDGET_MS: u64 = 120_000;

/// Default begin budget: a background writer waits out even a long foreign
/// transaction.
pub const RETRY_BUDGET: Duration = Duration::from_millis(RETRY_BUDGET_MS);

/// Startup budget: an opener on the interactive first-frame path (schema
/// bootstrap of a cold database) gives up this fast instead of parking the
/// UI behind a foreign write lock for the whole default budget. The error
/// surfaces to the caller, which decides how to degrade.
pub const STARTUP_RETRY_BUDGET: Duration = Duration::from_secs(5);

/// Backoff before retry `attempt` (the count of begins failed so far).
///
/// Exponential growth from [`RETRY_BACKOFF_START_MS`] capped at
/// [`RETRY_BACKOFF_MAX_MS`], plus jitter of up to a quarter of the base
/// derived from `jitter_entropy` (supplied so the schedule stays a pure,
/// unit-pinnable function). `None` once `elapsed_ms` consumed the whole
/// `budget_ms` retry budget.
fn begin_retry_delay(
    attempt: u32,
    elapsed_ms: u64,
    budget_ms: u64,
    jitter_entropy: u64,
) -> Option<Duration> {
    if elapsed_ms >= budget_ms {
        return None;
    }
    let base = RETRY_BACKOFF_START_MS
        .saturating_mul(1_u64 << attempt.min(9))
        .min(RETRY_BACKOFF_MAX_MS);
    let jitter = jitter_entropy % base.div_ceil(4);
    Some(Duration::from_millis(base + jitter))
}

/// Whether the error chain reports a write-lock conflict (`Busy` /
/// `BusySnapshot`). Cross-process lock acquisition is a single non-blocking
/// fcntl try, so this is the only shape a contended `BEGIN IMMEDIATE` takes.
pub fn is_busy_conflict(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<turso::Error>().is_some_and(|error| {
            matches!(error, turso::Error::Busy(_) | turso::Error::BusySnapshot(_))
        })
    })
}

/// Clock-derived entropy for the jitter; hashing through a per-process seed
/// keeps retries from different processes desynchronized.
fn jitter_entropy() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(elapsed.as_secs());
    hasher.write_u64(u64::from(elapsed.subsec_nanos()));
    hasher.finish()
}

/// Backoff decision for a failed begin: retry only while the failure is a
/// cross-process write-lock conflict AND the connection is still in autocommit
/// (no transaction opened, so every retry is side-effect free). Anything else
/// — a different error, an unknown transaction state, or budget exhaustion —
/// surfaces immediately.
fn retry_delay(
    conn: &Connection,
    error: &anyhow::Error,
    attempt: u32,
    elapsed_ms: u64,
    budget_ms: u64,
) -> Option<Duration> {
    if conn.is_autocommit().unwrap_or(false) && is_busy_conflict(error) {
        begin_retry_delay(attempt, elapsed_ms, budget_ms, jitter_entropy())
    } else {
        None
    }
}

async fn backoff(attempt: u32, delay: Duration) {
    tracing::warn!(
        attempt = attempt + 1,
        wait_ms = delay.as_millis() as u64,
        "database write lock busy at BEGIN; backing off before retry"
    );
    tokio::time::sleep(delay).await;
}

/// Execute `begin_sql`, retrying cross-process write-lock conflicts with
/// bounded backoff for at most [`RETRY_BUDGET`]. The caller keeps ownership
/// of COMMIT/ROLLBACK.
pub async fn begin_with_retry(conn: &Connection, begin_sql: &str) -> Result<()> {
    begin_with_retry_bounded(conn, begin_sql, RETRY_BUDGET).await
}

/// [`begin_with_retry`] with a caller-chosen wall-clock budget. A startup
/// opener passes [`STARTUP_RETRY_BUDGET`] so a foreign write lock fails it
/// fast instead of stalling the first frame.
pub async fn begin_with_retry_bounded(
    conn: &Connection,
    begin_sql: &str,
    budget: Duration,
) -> Result<()> {
    let budget_ms = budget.as_millis() as u64;
    let started = std::time::Instant::now();
    let mut attempt: u32 = 0;
    loop {
        let failure = match conn.prepare_cached(begin_sql).await {
            Ok(mut statement) => statement.execute(()).await.err(),
            Err(error) => Some(error),
        };
        let Some(error) = failure else {
            return Ok(());
        };
        let error = anyhow::Error::new(error).context("begin transaction");
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let Some(delay) = retry_delay(conn, &error, attempt, elapsed_ms, budget_ms) else {
            return Err(error);
        };
        backoff(attempt, delay).await;
        attempt += 1;
    }
}

/// Begin an immediate transaction, retrying cross-process write-lock
/// conflicts with bounded backoff. `Transaction::new_unchecked` only wraps
/// the connection once the BEGIN succeeded, so a failed begin leaves no
/// transaction and every retry is side-effect free.
pub async fn immediate_with_retry<'conn>(conn: &'conn Connection) -> Result<Transaction<'conn>> {
    immediate_with_retry_bounded(conn, RETRY_BUDGET).await
}

/// [`immediate_with_retry`] with a caller-chosen wall-clock budget.
pub async fn immediate_with_retry_bounded<'conn>(
    conn: &'conn Connection,
    budget: Duration,
) -> Result<Transaction<'conn>> {
    let budget_ms = budget.as_millis() as u64;
    let started = std::time::Instant::now();
    let mut attempt: u32 = 0;
    loop {
        let error = match Transaction::new_unchecked(conn, TransactionBehavior::Immediate).await {
            Ok(transaction) => return Ok(transaction),
            Err(error) => anyhow::Error::new(error).context("begin transaction"),
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let Some(delay) = retry_delay(conn, &error, attempt, elapsed_ms, budget_ms) else {
            return Err(error);
        };
        backoff(attempt, delay).await;
        attempt += 1;
    }
}

/// Begin `begin_sql` with retry, run `work`, then commit on success or roll
/// back on error. A failed rollback is logged and swallowed — never a panic
/// (the pool's incomplete-write guard still rejects a dirty lease).
pub async fn run_tx<F, Fut, T>(conn: &Connection, begin_sql: &str, work: F) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    run_tx_bounded(conn, begin_sql, RETRY_BUDGET, work).await
}

/// [`run_tx`] whose begin retries stop after `budget`.
pub async fn run_tx_bounded<F, Fut, T>(
    conn: &Connection,
    begin_sql: &str,
    budget: Duration,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    anyhow::ensure!(conn.is_autocommit()?, "nested storage transaction");
    begin_with_retry_bounded(conn, begin_sql, budget).await?;
    match work().await {
        Ok(val) => {
            let commit = match conn.prepare_cached("COMMIT").await {
                Ok(mut statement) => statement.execute(()).await,
                Err(error) => Err(error),
            };
            if let Err(error) = commit {
                let _ = conn.execute("ROLLBACK", ()).await;
                return Err(error).context("commit transaction");
            }
            Ok(val)
        }
        Err(e) => {
            if let Err(rb) = conn.execute("ROLLBACK", ()).await {
                tracing::warn!(error = %rb, "transaction rollback failed (swallowed)");
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_retry_delay_grows_exponentially_then_caps() {
        let exact = |attempt: u32| {
            begin_retry_delay(attempt, 0, RETRY_BUDGET_MS, 0)
                .unwrap()
                .as_millis()
        };
        assert_eq!(exact(0), 2);
        assert_eq!(exact(1), 4);
        assert_eq!(exact(2), 8);
        assert_eq!(exact(3), 16);
        assert_eq!(exact(4), 32);
        assert_eq!(exact(5), 64);
        assert_eq!(exact(6), 128);
        assert_eq!(exact(7), 256);
        assert_eq!(exact(8), 512);
        assert_eq!(exact(9), 1_000, "1024 ms is capped at the ceiling");
        assert_eq!(exact(12), 1_000);
    }

    #[test]
    fn begin_retry_delay_jitter_stays_within_a_quarter_of_base() {
        // attempt 5 has a 64 ms base, so the jitter quarter is 0..=15.
        let with = |jitter: u64| {
            begin_retry_delay(5, 0, RETRY_BUDGET_MS, jitter)
                .unwrap()
                .as_millis()
        };
        assert_eq!(with(0), 64);
        for jitter in [1u64, 7, 15, 16, 10_000, u64::MAX] {
            assert_eq!(with(jitter), u128::from(64 + jitter % 16));
        }
    }

    #[test]
    fn begin_retry_delay_stops_once_the_budget_is_spent() {
        assert!(begin_retry_delay(0, RETRY_BUDGET_MS, RETRY_BUDGET_MS, 0).is_none());
        assert!(begin_retry_delay(0, RETRY_BUDGET_MS - 1, RETRY_BUDGET_MS, 0).is_some());
    }

    /// The startup budget is a strict prefix of the default schedule: every
    /// delay that fits the default budget also fits a longer one, and the
    /// short budget cuts the same schedule off at its own wall clock.
    #[test]
    fn startup_budget_cuts_the_same_schedule_short() {
        let startup_ms = STARTUP_RETRY_BUDGET.as_millis() as u64;
        assert_eq!(startup_ms, 5_000);
        assert!(startup_ms < RETRY_BUDGET_MS);
        assert!(begin_retry_delay(0, startup_ms, startup_ms, 0).is_none());
        assert!(begin_retry_delay(3, startup_ms - 1, startup_ms, 0).is_some());
        // The backoff curve itself does not depend on the budget.
        for attempt in 0..8 {
            let a = begin_retry_delay(attempt, 0, startup_ms, 0).unwrap();
            let b = begin_retry_delay(attempt, 0, RETRY_BUDGET_MS, 0).unwrap();
            assert_eq!(a, b);
        }
    }

    #[test]
    fn budgets_are_exposed_as_durations() {
        assert_eq!(RETRY_BUDGET, Duration::from_millis(RETRY_BUDGET_MS));
        assert_eq!(RETRY_BUDGET, Duration::from_secs(120));
    }

    #[test]
    fn busy_errors_are_detected_through_context_wrappers() {
        let wrapped = |error: turso::Error| {
            is_busy_conflict(&anyhow::Error::from(error).context("begin transaction"))
        };
        assert!(wrapped(turso::Error::Busy("database is locked".into())));
        assert!(wrapped(turso::Error::BusySnapshot("wal".into())));
        assert!(!wrapped(turso::Error::Constraint("fk".into())));
        assert!(!wrapped(turso::Error::Corrupt("bad page".into())));
    }
}
