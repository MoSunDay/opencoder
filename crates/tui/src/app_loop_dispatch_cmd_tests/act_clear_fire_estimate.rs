//! The fired clear-context guard requests its `[tok cost]` estimate — and
//! raises its flash — under the MODE the fold enters (`act`), exactly like
//! the `/act` mode-switch dispatch. Never under the command name:
//! `act_clear_context` resolves to no agent, so its estimate is 0, and the
//! ticker serves the newest slot entry first and clears the rest, so that
//! zero would land in `sys_tokens` and evict the real in-flight estimate
//! queued behind it (blank `[tok cost]` chip, and a flash naming a mode
//! that does not exist).

use super::*;
use crate::clear_confirm::CLEAR_CONTEXT_MODE;

/// Run the ticker-side backfill (the same `apply` the anim ticker calls)
/// until the slot's newest request lands; returns the landed `sys_tokens`.
async fn ticker_lands(mut sys_tokens: u64) -> u64 {
    for _ in 0..500 {
        if crate::sys_tokens_bg::apply(&mut sys_tokens) {
            return sys_tokens;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the fire's estimate did not land in time");
}

/// Firing from an idle plan session: the flash reads `→ act mode`, the
/// request is registered under `act` (the slot names it before the value
/// even lands) and nothing is ever requested under the command's name; the
/// ticker then lands the real act estimate — the sync path's number, > 0 —
/// into `sys_tokens`.
#[tokio::test]
async fn fired_guard_requests_the_estimate_under_the_act_mode() {
    // One guard for the fire AND the waits below: the slot stays pinned to
    // this test's request until the ticker-side assertion collected it.
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let (flow, running, mut cmd_rx, _admit_rx, mode_flash, _body_pending, _history, sys_tokens) =
        act_clear::fire_armed_locked(
            crate::clear_confirm::arm(Some("finish the summary".into()), None),
            &mut chat,
            false,
        )
        .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "the clear turn starts from idle");
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => {
            assert_eq!(text, "/act_clear_context finish the summary")
        }
        other => panic!("expected compound Prompt, got {other:?}"),
    }

    // The flash names the mode entered, not the command (same wording as
    // the `/act` switch dispatch).
    assert_eq!(mode_flash, Some(("\u{2192} act mode".to_string(), 0)));

    // Registered under the mode's name at once (the tag is readable before
    // the blocking estimate lands); the command's name is never requested.
    let tags = crate::sys_tokens_bg::pending_tags();
    assert_eq!(
        tags.last().map(String::as_str),
        Some(CLEAR_CONTEXT_MODE),
        "the fire's request must be the newest slot entry, tagged by mode: {tags:?}"
    );
    assert_eq!(
        crate::sys_tokens_bg::poll_named("act_clear_context"),
        None,
        "no estimate is ever requested under the command name"
    );

    // The ticker lands the real estimate: the sync path's number for the
    // mode, and a non-zero one (the old command-name request landed 0).
    let want = crate::app_helpers::sys_tokens_for(CLEAR_CONTEXT_MODE, Path::new("."), None);
    assert!(want > 0, "the fold's target mode must resolve to an agent");
    let landed = ticker_lands(sys_tokens).await;
    assert!(
        landed > 0,
        "the landed estimate must not be the 0 of a non-agent"
    );
    assert_eq!(landed, want, "the estimate equals the sync act estimate");
}
