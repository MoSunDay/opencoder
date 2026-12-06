use crate::{release::Lifecycle, AppState};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use opencoder_core::ontology::Capability;
use opencoder_ontology::{AppError, CatalogOperation};
use serde_json::Value;
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

struct Active(Arc<Lifecycle>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.requests.fetch_sub(1, Ordering::SeqCst);
        self.0.changed.notify_waiters();
    }
}

/// Timer cycles within this window may skip catalog writes when the freshly
/// built snapshot matches the last successful Apply; afterwards a full cycle
/// re-runs to reaffirm and heal out-of-band catalog edits.
const MEMO_TTL: Duration = Duration::from_secs(10 * 60);

/// Normal timer cadence: a change notification, fresh entries, a MEMO_TTL
/// expiry forcing the heal cycle, or an error all schedule the next cycle this
/// soon.
const CYCLE_INTERVAL: Duration = Duration::from_secs(30);

/// Idle cadence after the first consecutive memo hit: the hit proved the source
/// snapshot matches the last Apply, so the next full snapshot build (Config
/// load, capability walks, fs scans — the dominant idle cost) can wait.
const MEMO_IDLE_INTERVAL: Duration = Duration::from_secs(120);

/// Upper bound of the idle backoff. It stays far inside MEMO_TTL, so the 600s
/// forced heal guarantee is unaffected by the backoff.
const MEMO_IDLE_CAP: Duration = Duration::from_secs(300);

/// Advance the streak of consecutive memo hits after a finished cycle. A change
/// notification (`changed`) or a cycle that did real work (changed entries, a
/// TTL-expiry heal, an error) clears the streak, so idle backoff never delays a
/// fresh change.
fn advance_hits(hits: u32, changed: bool, memo_hit: bool) -> u32 {
    if changed || !memo_hit {
        0
    } else {
        hits.saturating_add(1)
    }
}

/// Wait before the next timer cycle, given the consecutive memo-hit streak and
/// whether the previous wait was cut short by a change notification. Schedule:
/// change notification or no hit yet (fresh work, heal, error) → 30s; first
/// consecutive hit → 120s; second → 240s; third and later → 300s cap.
fn next_interval(hits: u32, changed: bool) -> Duration {
    if changed || hits == 0 {
        return CYCLE_INTERVAL;
    }
    match hits {
        1 => MEMO_IDLE_INTERVAL,
        2 => MEMO_IDLE_INTERVAL * 2,
        _ => MEMO_IDLE_CAP,
    }
}

/// In-process memory of the last successful Apply, used only by the timer.
#[derive(Default)]
struct Memo {
    entries: Vec<Capability>,
    applied_at: Option<Instant>,
}

impl Memo {
    fn skips(&self, entries: &[Capability], now: Instant) -> bool {
        self.applied_at.is_some_and(|applied_at| {
            now.duration_since(applied_at) < MEMO_TTL && self.entries == entries
        })
    }
}

/// A finished cycle: the caller-visible result plus the memo carried into the
/// next timer cycle. Any failure drops the memo so the next cycle retries the
/// full path. `memo_hit` marks cycles that skipped the writer lease and Apply
/// because the fresh snapshot matched the memo.
struct Outcome {
    result: Result<Value, AppError>,
    memo: Option<Memo>,
    memo_hit: bool,
}

pub(super) async fn synchronize(
    state: &Arc<AppState>,
    env: String,
    check: bool,
) -> Result<Value, AppError> {
    cycle(state, env, check, None).await.result
}

async fn cycle(state: &Arc<AppState>, env: String, check: bool, memo: Option<Memo>) -> Outcome {
    let active = {
        let _gate = state.lifecycle.request_gate.lock().unwrap();
        if state.lifecycle.retiring.load(Ordering::SeqCst) {
            return Outcome {
                result: Err(AppError::dependency("Server is retiring")),
                memo: None,
                memo_hit: false,
            };
        }
        state.lifecycle.requests.fetch_add(1, Ordering::SeqCst);
        Active(state.lifecycle.clone())
    };
    let state = state.clone();
    // A disconnected explicit caller cannot cancel an accepted synchronization.
    let joined = tokio::spawn(async move {
        let _active = active;
        let ontology = state.ontology.as_ref().ok_or(AppError::NotFound)?;
        let _lock = state
            .fleet
            .request_lock("ontology_catalog", &env)
            .await
            .map_err(AppError::from)?;
        // Timer cycles build the source snapshot before any catalog write: the
        // snapshot is the change detector and source reads stay serialized by
        // the request lock above. An unchanged Apply inside the memo TTL skips
        // the writer lease, Start and Apply entirely.
        let snapshot = match memo.as_ref() {
            Some(_) => Some(super::source::snapshot(&state).await),
            None => None,
        };
        let skip = matches!(
            (memo.as_ref(), snapshot.as_ref()),
            (Some(memo), Some(Ok(entries))) if memo.skips(entries, Instant::now())
        );
        if skip {
            return Ok(Outcome {
                result: Ok(Value::Null),
                memo,
                memo_hit: true,
            });
        }
        let _writer = if check {
            None
        } else {
            super::ownership::writer(&state.lifecycle).await?
        };
        if state.lifecycle.retiring.load(Ordering::SeqCst) {
            return Err(AppError::dependency("Server is retiring"));
        }
        if !check {
            ontology
                .catalog(env.clone(), CatalogOperation::Start)
                .await?;
        }
        let snapshot = match snapshot {
            Some(result) => result,
            None => super::source::snapshot(&state).await,
        };
        let entries = match snapshot {
            Ok(entries) => entries,
            Err(error) => {
                if !check {
                    ontology
                        .catalog(env.clone(), CatalogOperation::Error(error.to_string()))
                        .await?;
                }
                return Err(AppError::dependency(error.to_string()));
            }
        };
        let memo_entries = (!check && memo.is_some()).then(|| entries.clone());
        let result = ontology
            .catalog(
                env.clone(),
                if check {
                    CatalogOperation::Check(entries)
                } else {
                    CatalogOperation::Apply(entries)
                },
            )
            .await;
        if !check {
            if let Err(error) = &result {
                let _ = ontology
                    .catalog(env, CatalogOperation::Error(error.to_string()))
                    .await;
            }
        }
        // Refresh the memo only after a successful Apply.
        let memo = match (&result, memo_entries) {
            (Ok(_), Some(entries)) => Some(Memo {
                entries,
                applied_at: Some(Instant::now()),
            }),
            _ => memo,
        };
        Ok(Outcome {
            result,
            memo,
            memo_hit: false,
        })
    })
    .await;
    match joined {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => Outcome {
            result: Err(error),
            memo: None,
            memo_hit: false,
        },
        Err(error) => Outcome {
            result: Err(AppError::dependency(error.to_string())),
            memo: None,
            memo_hit: false,
        },
    }
}

pub(crate) fn start(state: &Arc<AppState>) {
    if state.ontology.is_none() || state.lifecycle.catalog_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        // Only this timer path consults the memo; explicit API synchronizations
        // always run the full cycle.
        let mut memo: Option<Memo> = None;
        // Cadence state: consecutive memo-hit streak and whether the previous
        // wait was cut short by a change notification.
        let mut hits = 0u32;
        let mut changed = false;
        loop {
            let Some(state) = weak.upgrade() else {
                return;
            };
            if state.lifecycle.retiring.load(Ordering::SeqCst) {
                return;
            }
            let outcome = cycle(&state, "debug".into(), false, memo.take()).await;
            memo = outcome.memo;
            if let Err(error) = outcome.result {
                tracing::warn!(%error, "Ontology capability synchronization failed");
            }
            hits = advance_hits(hits, changed, outcome.memo_hit);
            // Keep only Lifecycle while waiting, so dropping AppState stops the task.
            let lifecycle = state.lifecycle.clone();
            drop(state);
            // A memo hit means the freshly built snapshot matched the last
            // Apply, so the next expensive snapshot build can wait longer; each
            // further consecutive hit backs off towards MEMO_IDLE_CAP, while
            // changed entries, a TTL expiry forcing a full heal cycle, an error,
            // or any change notification restores the normal cadence. The notify
            // arm stays ahead of the sleep, so explicit synchronizations remain
            // immediate.
            tokio::select! {
                _ = lifecycle.retired() => return,
                _ = lifecycle.catalog_changed.notified() => changed = true,
                _ = tokio::time::sleep(next_interval(hits, changed)) => changed = false,
            }
        }
    });
}

pub(crate) async fn notify_changes(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let changes_definition = !matches!(request.method().as_str(), "GET" | "HEAD" | "OPTIONS")
        && matches!(
            opencoder_core::ontology::platform_for_path(request.uri().path()),
            Some("agents" | "dag" | "todo" | "teams" | "brain" | "harness")
        );
    let response = next.run(request).await;
    if changes_definition && response.status().is_success() {
        state.lifecycle.catalog_changed.notify_one();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(keys: &[&str]) -> Vec<Capability> {
        keys.iter()
            .map(|key| Capability {
                key: (*key).into(),
                ..Default::default()
            })
            .collect()
    }

    // The sync loop itself needs a full AppState, so the timer's no-op
    // decision is covered through this pure helper.
    #[test]
    fn memo_skips_only_recent_unchanged_entries() {
        let now = Instant::now();
        let memo = Memo {
            entries: entries(&["a", "b"]),
            applied_at: Some(now),
        };
        assert!(memo.skips(&entries(&["a", "b"]), now));
        assert!(memo.skips(
            &entries(&["a", "b"]),
            now + MEMO_TTL - Duration::from_secs(1)
        ));
        // At or beyond the TTL the full cycle re-runs to heal drift.
        assert!(!memo.skips(&entries(&["a", "b"]), now + MEMO_TTL));
        assert!(!memo.skips(&entries(&["a"]), now));
        assert!(!memo.skips(&entries(&["a", "b", "c"]), now));
        assert!(!memo.skips(&entries(&["b", "a"]), now));
        // Never applied (initial state) or cleared after a failure.
        assert!(!Memo::default().skips(&[], now));
    }

    #[test]
    fn next_interval_keeps_normal_cadence_for_fresh_work_and_changes() {
        // No memo hit yet: startup, changed entries, TTL-expiry heal, errors.
        assert_eq!(next_interval(0, false), Duration::from_secs(30));
        // Any change notification restores the normal cadence immediately,
        // even in the middle of an idle backoff.
        assert_eq!(next_interval(0, true), Duration::from_secs(30));
        assert_eq!(next_interval(1, true), Duration::from_secs(30));
        assert_eq!(next_interval(3, true), Duration::from_secs(30));
    }

    #[test]
    fn next_interval_backs_off_across_consecutive_memo_hits() {
        // 120s → 240s → 300s cap, then the cap is honored.
        assert_eq!(next_interval(1, false), Duration::from_secs(120));
        assert_eq!(next_interval(2, false), Duration::from_secs(240));
        assert_eq!(next_interval(3, false), Duration::from_secs(300));
        assert_eq!(next_interval(4, false), Duration::from_secs(300));
        assert_eq!(next_interval(u32::MAX, false), Duration::from_secs(300));
        assert_eq!(MEMO_IDLE_CAP, Duration::from_secs(300));
    }

    #[test]
    fn next_interval_stays_inside_the_heal_window() {
        // The forced heal cycle still runs within MEMO_TTL (600s).
        for hits in 0..=8 {
            assert!(next_interval(hits, false) < MEMO_TTL);
        }
    }

    #[test]
    fn advance_hits_counts_only_uninterrupted_memo_hits() {
        let mut hits = 0;
        for expected in [1, 2, 3, 4] {
            hits = advance_hits(hits, false, true);
            assert_eq!(hits, expected);
        }
        // A change notification clears the streak even if that cycle hit.
        assert_eq!(advance_hits(hits, true, true), 0);
        // Changed entries, a TTL-expiry heal cycle and errors all clear it too.
        assert_eq!(advance_hits(hits, false, false), 0);
        assert_eq!(advance_hits(0, true, false), 0);
        // The streak saturates instead of overflowing.
        assert_eq!(advance_hits(u32::MAX, false, true), u32::MAX);
    }

    #[test]
    fn cadence_rounds_follow_the_documented_schedule() {
        // Fresh Apply, then four idle hits, then a change notification and the
        // following idle hit.
        let rounds = [
            (false, false),
            (false, true),
            (false, true),
            (false, true),
            (false, true),
            (true, true),
            (false, true),
        ];
        let mut hits = 0;
        let mut delays = Vec::new();
        for (changed, memo_hit) in rounds {
            hits = advance_hits(hits, changed, memo_hit);
            delays.push(next_interval(hits, changed));
        }
        assert_eq!(
            delays,
            vec![
                Duration::from_secs(30),
                Duration::from_secs(120),
                Duration::from_secs(240),
                Duration::from_secs(300),
                Duration::from_secs(300),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ]
        );
    }
}
