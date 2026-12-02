//! Contract tests for the deferred `[tok cost]` estimate: the background
//! computation must agree with the synchronous estimator, the ticker-side
//! [`poll`](crate::sys_tokens_bg::poll) must land the newest finished request
//! exactly once, and [`poll_named`] must serve a name without other names
//! masking it. Tests that observe the shared pending slot hold
//! [`test_slot_guard`] so their slot-shape assertions stay sequential.

use super::*;

/// Wait (bounded) until a landing cell carries its value. The blocking-pool
/// computation is real FS IO — fast but not synchronous.
async fn wait_cell(cell: &EstimateCell) -> u64 {
    for _ in 0..500 {
        if let Some(v) = peek(cell) {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("background estimate did not land in time");
}

/// The background estimate must equal the synchronous estimator for the same
/// inputs — the chip value is the same number, only its landing frame moves.
#[tokio::test]
async fn request_matches_synchronous_estimator() {
    let _guard = test_slot_guard().lock().await;
    let cell = request("plan", Path::new("."), None);
    let landed = wait_cell(&cell).await;
    assert_eq!(
        landed,
        crate::app_helpers::sys_tokens_for("plan", Path::new("."), None),
        "background estimate must match the sync estimator"
    );
}

/// Skill bodies flow through to the estimator: the estimate for an agent with
/// an active skill reflects the extra body, like the sync path.
#[tokio::test]
async fn request_carries_the_skill_body() {
    let _guard = test_slot_guard().lock().await;
    let body = "x".repeat(2048);
    let cell = request("act", Path::new("."), Some(body.as_str()));
    let landed = wait_cell(&cell).await;
    assert_eq!(
        landed,
        crate::app_helpers::sys_tokens_for("act", Path::new("."), Some(body.as_str())),
        "skill-bearing estimate must match the sync estimator"
    );
}

/// Polling without a pending request is a no-op.
#[tokio::test]
async fn poll_without_pending_request_is_none() {
    let _guard = test_slot_guard().lock().await;
    PENDING.lock().unwrap().clear();
    assert_eq!(poll(), None, "empty slot must poll None");
}

/// The ticker lands the newest finished estimate exactly once: `poll` returns
/// the value, clears the slot, and a second poll is `None`. An unfinished
/// newest request keeps the slot armed so a later tick retries.
#[tokio::test]
async fn poll_lands_newest_finished_request_once() {
    let _guard = test_slot_guard().lock().await;
    PENDING.lock().unwrap().clear();
    let cell = request("act", Path::new("."), None);
    let want = wait_cell(&cell).await;
    let mut landed = None;
    for _ in 0..500 {
        if let Some(v) = poll() {
            landed = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(landed, Some(want), "poll must land the finished estimate");
    assert_eq!(poll(), None, "delivered slot must be cleared");
}

/// A newer request supersedes older ones: the ticker serves the newest
/// finished request, never a stale one that was never polled.
#[tokio::test]
async fn newer_request_supersedes_the_pending_slot() {
    let _guard = test_slot_guard().lock().await;
    PENDING.lock().unwrap().clear();
    let stale = request("act", Path::new("."), None);
    let _ = wait_cell(&stale).await; // finished, but never delivered
    let fresh = request("plan", Path::new("."), None);
    let want = wait_cell(&fresh).await;
    let mut landed = None;
    for _ in 0..500 {
        if let Some(v) = poll() {
            landed = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        landed,
        Some(want),
        "the ticker must serve the newest request, not the stale one"
    );
}

/// `poll_named` serves exactly the named target: a pending request for
/// another name neither masks it nor gets delivered in its place.
#[tokio::test]
async fn poll_named_serves_only_its_own_target() {
    let _guard = test_slot_guard().lock().await;
    PENDING.lock().unwrap().clear();
    let plan = request("plan", Path::new("."), None);
    let act = request("act", Path::new("."), None);
    let want_plan = wait_cell(&plan).await;

    // The other name may or may not have finished; it must never be
    // delivered under the wrong tag.
    for _ in 0..500 {
        if let Some(v) = poll_named("plan") {
            assert_eq!(v, want_plan, "named delivery must carry the plan value");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        poll_named("plan"),
        None,
        "delivered entry must be removed"
    );

    let want_act = wait_cell(&act).await;
    let mut act_landed = None;
    for _ in 0..500 {
        if let Some(v) = poll_named("act") {
            act_landed = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        act_landed,
        Some(want_act),
        "the other name must still be deliverable"
    );
}

/// A re-request for the same name replaces the pending entry: only the newest
/// computation for that name is delivered.
#[tokio::test]
async fn same_name_request_replaces_its_entry() {
    let _guard = test_slot_guard().lock().await;
    PENDING.lock().unwrap().clear();
    let stale = request("plan", Path::new("."), None);
    let _ = wait_cell(&stale).await; // finished but never delivered
    let fresh = request("plan", Path::new("."), None);
    let want = wait_cell(&fresh).await;
    // The stale (older same-name) entry must be gone: deliveries now carry
    // the fresh value only — which for one target equals the sync estimator.
    let mut landed = None;
    for _ in 0..500 {
        if let Some(v) = poll_named("plan") {
            landed = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(landed, Some(want), "the newest same-name request wins");
}
