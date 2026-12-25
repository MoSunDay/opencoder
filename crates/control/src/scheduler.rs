//! Control-plane cron scheduler: fires stored schedule jobs through the
//! existing execution entries (`executions::submit` for agent/team/todos/dag,
//! `brain_runs::create` for brain).
//!
//! The loop reuses the outbox pattern (`release::outbox::start`): an
//! `AtomicBool` lifecycle guard makes double-start a no-op, a weak handle
//! lets the server exit, and `lifecycle.retired()` breaks the sleep. Since
//! schema v27 the Turso `schedules` table is the definition source of
//! truth (CRUD via `POST/PUT/PATCH/DELETE /api/schedules`); the legacy
//! `schedules.json` is only a one-time bootstrap seed, and its
//! `scan_interval_secs` stays the ops knob (hot-read every loop). This loop
//! only submits executions and writes the `schedule_runs` ledger.
//!
//! Timing contract: every fire gets a deterministic id
//! `<kind>-<schedule_id>-<scheduled_for_ms>`, so re-firing a tick is
//! idempotent end to end. On catch-up only the most recent missed tick
//! fires — older ticks are recorded as `missed`. Creation, edits and re-enabling
//! start a new scheduling baseline; ticks before it are never backfilled.
//! Unresolved errors retry for up to one hour while the definition is unchanged;
//! durable dispatch rejections retain their failure and wait for the next tick.

use crate::{api, AppState};
use opencoder_core::{
    config::{ScheduleJob, ScheduleKind, ScheduleOverlap},
    fleet::*,
    message::now_ms,
    schedule::{parse_timezone, render_params, CronExpr},
};
use opencoder_store::{
    ScheduleDefRecord, ScheduleRunRecord, SCHEDULE_RUN_ERROR, SCHEDULE_RUN_FIRED,
    SCHEDULE_RUN_MISSED,
};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};

mod interval_cache;
pub mod telemetry;
mod timing;

/// Scan cadence when `schedules.json` does not pin `scan_interval_secs`.
const DEFAULT_SCAN_SECS: u64 = 15;
/// Upper safety-net sleep cap when enabled schedules exist.
const MAX_NEXT_FIRE_SLEEP_SECS: u64 = 60;
const MIN_NEXT_FIRE_SLEEP_MS: u64 = 250;

pub fn start(state: &Arc<AppState>) {
    if state
        .lifecycle
        .schedule_started
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut interval = DEFAULT_SCAN_SECS;
        let mut interval_cache = interval_cache::IntervalCache::new(DEFAULT_SCAN_SECS);
        let mut pending = HashMap::new();
        loop {
            let Some(state) = weak.upgrade() else {
                return;
            };
            if state
                .lifecycle
                .retiring
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            // Arm wakeup BEFORE scanning so schedule CRUD mutations racing the
            // DB read never get missed.
            let wakeup = state.schedule_wakeup.notified();
            tokio::pin!(wakeup);
            wakeup.as_mut().enable();

            state.lifecycle.scheduler.scan_started(now_ms());
            let next_sleep = match scan(&state, &mut pending, interval).await {
                Ok(sleep) => sleep,
                Err(error) => {
                    state.lifecycle.scheduler.scan_error();
                    tracing::error!(%error, "schedule scan failed");
                    Some(Duration::from_secs(interval))
                }
            };
            state.lifecycle.scheduler.scan_completed(now_ms());

            match next_sleep {
                None => {
                    // 0 enabled schedules: park until a schedule mutation or retirement
                    // (0 idle DB scans, 0 disk stat calls).
                    tokio::select! {
                        _ = &mut wakeup => {}
                        _ = state.lifecycle.retired() => return,
                    }
                }
                Some(sleep_dur) => {
                    tokio::select! {
                        _ = tokio::time::sleep(sleep_dur) => {}
                        _ = &mut wakeup => {}
                        _ = state.lifecycle.retired() => return,
                    }
                    // Pick up `scan_interval_secs` edits without blocking async workers.
                    let (next_interval, next_cache) = interval_cache::load_scan_interval_secs(
                        state.workdir.clone(),
                        interval_cache,
                        DEFAULT_SCAN_SECS,
                    )
                    .await;
                    interval = next_interval;
                    interval_cache = next_cache;
                }
            }
        }
    });
}

/// One scan pass: fire every enabled job's due tick. Definitions come from
/// the Store (`schedules` table — the same source the list surface shows);
/// per-job errors are logged and swallowed — a broken job must not starve
/// the others, and a store read failure only delays this scan.
async fn scan(
    state: &Arc<AppState>,
    pending: &mut HashMap<String, tokio::task::JoinHandle<()>>,
    retry_interval_secs: u64,
) -> Result<Option<Duration>, anyhow::Error> {
    pending.retain(|_, task| !task.is_finished());
    let defs = match state.store.list_schedules().await {
        Ok(defs) => defs,
        Err(error) => {
            state.lifecycle.scheduler.scan_error();
            tracing::error!(%error, "schedule scan read failed");
            return Ok(Some(Duration::from_secs(retry_interval_secs)));
        }
    };
    let mut enabled_count = 0usize;
    let mut earliest_next_ms: Option<i64> = None;
    let scan_now = now_ms();
    for def in defs.iter().filter(|def| def.job.enabled) {
        enabled_count += 1;
        let job = &def.job;
        if pending.contains_key(&job.id) {
            continue;
        }
        // Fail-soft: a structurally invalid job (bad cron / params / target
        // contract) is skipped with a warning; it must not starve the rest.
        if let Err(error) = job.validate() {
            state.lifecycle.scheduler.scan_error();
            tracing::warn!(schedule = %job.id, %error, "invalid schedule skipped");
            continue;
        }
        // A slow admission must not suspend scans of unrelated schedules.
        // Keep one in-flight fire per definition, including across scans;
        // durable outbox identity still governs retries after a restart.
        let state = state.clone();
        let def = def.clone();
        pending.insert(
            job.id.clone(),
            tokio::spawn(async move {
                if let Err(error) = fire_due(&state, &def).await {
                    state.lifecycle.scheduler.scan_error();
                    tracing::warn!(schedule = %def.job.id, %error, "schedule fire failed");
                }
            }),
        );
        if let Ok(expr) = CronExpr::parse(&job.cron, job.timezone.as_deref()) {
            if let Some(next_tick) = expr.next_after(opencoder_core::schedule::to_utc(scan_now)) {
                let ts = next_tick.timestamp_millis();
                earliest_next_ms = Some(earliest_next_ms.map_or(ts, |cur| cur.min(ts)));
            }
        }
    }
    if enabled_count == 0 {
        return Ok(None);
    }
    let sleep_dur = match earliest_next_ms {
        Some(next_ms) => {
            let delta_ms = (next_ms - now_ms()).max(MIN_NEXT_FIRE_SLEEP_MS as i64) as u64;
            Duration::from_millis(delta_ms).min(Duration::from_secs(MAX_NEXT_FIRE_SLEEP_SECS))
        }
        None => Duration::from_secs(retry_interval_secs.min(MAX_NEXT_FIRE_SLEEP_SECS)),
    };
    Ok(Some(sleep_dur))
}

/// Compute the ticks due for `job` and fire the newest (older → `missed`).
async fn fire_due(state: &Arc<AppState>, def: &ScheduleDefRecord) -> anyhow::Result<()> {
    let job = &def.job;
    let expr = CronExpr::parse(&job.cron, job.timezone.as_deref())
        .map_err(|error| anyhow::anyhow!("cron: {error}"))?;
    let now = opencoder_core::message::now_ms();
    let last = state.store.last_schedule_run(&job.id).await?;

    // `overlap: skip` — the previous fire is still executing; wait for a
    // later tick instead of stacking runs. Unknown execution ids (index
    // rotated away) count as finished.
    if job.overlap == ScheduleOverlap::Skip {
        if let Some(last) = &last {
            if last.status == SCHEDULE_RUN_FIRED {
                if let Some(execution_id) = &last.execution_id {
                    if let Ok(Some(index)) = state.fleet.index(execution_id).await {
                        if !index.status.terminal() {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    // A rejected receipt is final for this execution ID. Replaying it can
    // only return the saved rejection, even after the node has recovered.
    let retry_error = match &last {
        Some(last) if last.status == SCHEDULE_RUN_ERROR && job.kind != ScheduleKind::Brain => {
            !state
                .fleet
                .receipt("execution", &tick_execution_id(job, last.scheduled_for_ms))
                .await?
                .is_some_and(|receipt| receipt.phase == "rejected")
        }
        _ => true,
    };
    let Some(due) = timing::plan_due(&expr, def, last.as_ref(), now, retry_error) else {
        return Ok(());
    };
    if let Some(missed) = due.missed_for_ms {
        record_missed(state, job, missed, now).await;
    }
    fire_tick(state, job, due.scheduled_for_ms, now).await?;
    Ok(())
}

/// Fire one tick: submit through the existing entry and persist the ledger
/// row (fired / error). A submission failure lands as an `error` row and
/// retries unless durably rejected (see `fire_due`); the error also propagates so
/// the manual-fire endpoint (`POST /api/schedules/:id/run`) can surface it.
async fn fire_tick(
    state: &Arc<AppState>,
    job: &ScheduleJob,
    for_ms: i64,
    now: i64,
) -> anyhow::Result<String> {
    state.lifecycle.scheduler.fire_attempt();
    let execution_id = tick_execution_id(job, for_ms);
    let (status, failure) = match dispatch(state, job, &execution_id, for_ms).await {
        Ok(()) => (SCHEDULE_RUN_FIRED.to_string(), None),
        Err(error) => (SCHEDULE_RUN_ERROR.to_string(), Some(error.to_string())),
    };
    let rec = ScheduleRunRecord {
        schedule_id: job.id.clone(),
        kind: job.kind.as_str().to_string(),
        target: job.target.clone(),
        scheduled_for_ms: for_ms,
        fired_at_ms: now,
        execution_id: (status == SCHEDULE_RUN_FIRED).then(|| execution_id.clone()),
        status,
        error: failure.clone(),
        missed: false,
    };
    if let Err(error) = state.store.record_schedule_run(&rec).await {
        tracing::error!(schedule = %job.id, for_ms, %error, "record schedule run failed");
    }
    match failure {
        Some(error) => {
            state.lifecycle.scheduler.fire_error();
            Err(anyhow::anyhow!(error))
        }
        None => Ok(execution_id),
    }
}

fn tick_execution_id(job: &ScheduleJob, for_ms: i64) -> String {
    format!("{}-{}-{}", job.kind.as_str(), job.id, for_ms)
}

/// Manual fire (`POST /api/schedules/:id/run`): submit one tick NOW and
/// record it at `scheduled_for_ms = now` (the deterministic id keeps it
/// idempotent with itself, and the ledger row doubles as the scan cursor).
/// Deliberately bypasses `enabled` and `overlap: skip` — it is an explicit
/// operator action, not a cron tick.
pub(crate) async fn fire_now(state: &Arc<AppState>, job: &ScheduleJob) -> anyhow::Result<String> {
    fire_tick(state, job, now_ms(), now_ms()).await
}

/// Record an older, skipped tick (`missed` rows carry no execution).
async fn record_missed(state: &Arc<AppState>, job: &ScheduleJob, for_ms: i64, now: i64) {
    state.lifecycle.scheduler.missed_tick();
    let rec = ScheduleRunRecord {
        schedule_id: job.id.clone(),
        kind: job.kind.as_str().to_string(),
        target: job.target.clone(),
        scheduled_for_ms: for_ms,
        fired_at_ms: now,
        execution_id: None,
        status: SCHEDULE_RUN_MISSED.to_string(),
        error: None,
        missed: true,
    };
    if let Err(error) = state.store.record_schedule_run(&rec).await {
        tracing::error!(schedule = %job.id, for_ms, %error, "record missed tick failed");
    }
}

async fn dispatch(
    state: &Arc<AppState>,
    job: &ScheduleJob,
    execution_id: &str,
    for_ms: i64,
) -> Result<(), anyhow::Error> {
    let offset = parse_timezone(job.timezone.as_deref().unwrap_or("utc"))
        .map_err(|error| anyhow::anyhow!("timezone: {error}"))?;
    let tick = chrono::DateTime::from_timestamp_millis(for_ms)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&offset);
    let params = render_params(&json_params(job), tick)
        .map_err(|error| anyhow::anyhow!("params: {error}"))?;
    let node_id = job.node_id.clone();
    match job.kind {
        ScheduleKind::Agent | ScheduleKind::Team | ScheduleKind::Todos | ScheduleKind::Dag => {
            let reply = api::executions::submit(
                state,
                CreateExecution {
                    id: execution_id.to_string(),
                    kind: job.kind.execution_kind(),
                    target: Some(job.target.clone()),
                    input: params,
                    node_id,
                },
            )
            .await;
            if reply.status == 202 {
                return Ok(());
            }
            anyhow::bail!("submit status {}: {}", reply.status, reply.body);
        }
        ScheduleKind::Brain => {
            let response = api::brain_runs::runs::create(
                axum::extract::State(state.clone()),
                axum::Json(brain_run(execution_id, node_id, &params)?),
            )
            .await;
            let status = response.status().as_u16();
            if status == 202 || status == 200 {
                return Ok(());
            }
            anyhow::bail!("brain run status {status}");
        }
    }
}

fn json_params(job: &ScheduleJob) -> Value {
    Value::Object(
        job.params
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

/// Scheduled runs use exactly the same v3 admission contract as HTTP/CLI.
fn brain_run(execution_id: &str, node_id: Option<String>, params: &Value) -> anyhow::Result<Value> {
    anyhow::ensure!(
        params["schema_version"] == opencoder_core::brain::layered::LAYERED_SCHEMA_VERSION,
        "{}",
        opencoder_core::brain::layered::LAYERED_MIGRATION
    );
    let mut request = params.clone();
    request["id"] = serde_json::json!(execution_id);
    if let Some(node) = node_id {
        request["node_id"] = serde_json::json!(node);
    }
    Ok(request)
}
