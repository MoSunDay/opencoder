//! Grandchild `Subagent` cards exist only in the nested view being folded
//! (no store handle inside `ChatView::apply`), so the store-free reset fold
//! (`reset_fold::rebuild_view_from_messages`) carries them across instead of
//! rebuilding them from records — both child paths: the live
//! `SubagentChild(TranscriptReset)` routing and the persisted-event replay.

use super::replay::build_subagent_block;
use super::subagent_block_tests::{task_record, EmptyChildStore};
use super::subagent_compaction_tests::{child_view, flattened, summary_message};
use crate::chat::{ChatBlock, ChatView};
use opencoder_core::{ContentBlock, Message};
use opencoder_session::SessionEvent;
use opencoder_store::SubagentStatus;
use std::sync::Arc;

/// The assistant message that spawned subagent task `task_id`: its `task`
/// tool_use carries the task id (the identity `replay_one` keys on).
fn spawning_message(id: &str, task_id: &str) -> Message {
    let mut m = Message::assistant(id);
    m.blocks.push(ContentBlock::ToolUse {
        id: task_id.into(),
        name: "task".into(),
        input: serde_json::json!({ "prompt": "spawn" }),
    });
    m
}

fn child_event(id: &str, ev: SessionEvent) -> SessionEvent {
    SessionEvent::SubagentChild {
        id: id.into(),
        ev: Box::new(ev),
    }
}

/// A parent view whose child `s1` already dispatched grandchild `g1`.
fn parent_with_running_grandchild() -> ChatView {
    let mut parent = ChatView::default();
    parent.apply(&SessionEvent::SubagentStart {
        id: "s1".into(),
        kind: "explore".into(),
        prompt: "find x".into(),
        child_session_id: "c1".into(),
    });
    parent.apply(&child_event(
        "s1",
        SessionEvent::SubagentStart {
            id: "g1".into(),
            kind: "explore".into(),
            prompt: "scan".into(),
            child_session_id: "c1-g1".into(),
        },
    ));
    parent.apply(&child_event(
        "s1",
        SessionEvent::TextDelta("old work".into()),
    ));
    parent
}

fn subagent_card_positions(view: &ChatView) -> Vec<usize> {
    view.blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(b, ChatBlock::Subagent { .. }))
        .map(|(i, _)| i)
        .collect()
}

/// Grandchild cards live only in the child view (no store in `apply`): the
/// live nested reset re-attaches them right under the assistant message that
/// spawned them, the counters stay consistent with the visible cards, and a
/// later grandchild event still routes into the card.
#[test]
fn child_live_reset_reattaches_grandchild_cards_under_their_parent_message() {
    let mut parent = parent_with_running_grandchild();
    let folded = vec![
        summary_message("s1", "folded history"),
        spawning_message("a1", "g1"),
        Message::user("u2", "tail prompt"),
    ];
    parent.apply(&child_event("s1", SessionEvent::TranscriptReset(folded)));

    let view = child_view(&parent.blocks[0]);
    assert!(
        matches!(view.blocks.first(), Some(ChatBlock::Compaction { .. })),
        "summary stays the head"
    );
    let cards = subagent_card_positions(view);
    assert_eq!(cards.len(), 1, "the grandchild card survives the fold");
    let tail = view
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::User { .. }))
        .expect("tail prompt replayed");
    assert!(
        cards[0] > 0 && cards[0] < tail,
        "card under its parent message"
    );
    assert_eq!(view.subagents_total, 1);
    assert_eq!(view.subagents_running, 1);
    assert!(!flattened(view).contains("old work"));

    parent.apply(&child_event(
        "s1",
        child_event("g1", SessionEvent::TextDelta("grandchild work".into())),
    ));
    let view = child_view(&parent.blocks[0]);
    assert!(
        flattened(child_view(&view.blocks[cards[0]])).contains("grandchild work"),
        "routing into the re-attached card keeps working"
    );
}

/// A grandchild whose spawning message was folded away keeps its card — the
/// store replay keeps the record too, as a detached block ABOVE its
/// Compaction block — spliced in above the Compaction block the same way, so
/// the counters and the visible cards stay consistent across the nested
/// reset and the order matches the store-aware parent rebuild.
#[test]
fn child_live_reset_keeps_grandchild_cards_whose_spawning_message_was_folded() {
    let mut parent = parent_with_running_grandchild();
    let folded = vec![
        summary_message("s1", "folded history"),
        Message::user("u2", "tail prompt"),
    ];
    parent.apply(&child_event("s1", SessionEvent::TranscriptReset(folded)));

    let view = child_view(&parent.blocks[0]);
    let compaction_index = view
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::Compaction { .. }))
        .expect("the fold renders its Compaction block");
    let cards = subagent_card_positions(view);
    assert_eq!(cards.len(), 1, "the live card is kept, not dropped");
    assert!(
        cards[0] < compaction_index,
        "spliced ABOVE the Compaction block like the store replay's detached record (card at {}, Compaction at {})",
        cards[0],
        compaction_index
    );
    let tail = view
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::User { .. }))
        .expect("tail prompt replayed");
    assert!(
        compaction_index < tail,
        "the retained tail still renders below the Compaction block"
    );
    assert_eq!(view.subagents_total as usize, cards.len());
    assert_eq!(view.subagents_running, 1);
}

/// A non-compacting (clear-context) nested reset keeps the old shape: no
/// summary in the list means no Compaction block, and the carried card still
/// appends at the very end like an orphan task, below the retained tail.
#[test]
fn non_compacting_reset_still_appends_carried_cards() {
    let mut parent = parent_with_running_grandchild();
    let reset = vec![Message::user("u2", "tail prompt")];
    parent.apply(&child_event("s1", SessionEvent::TranscriptReset(reset)));

    let view = child_view(&parent.blocks[0]);
    assert!(
        !view
            .blocks
            .iter()
            .any(|b| matches!(b, ChatBlock::Compaction { .. })),
        "no summary in the list, no Compaction block"
    );
    let cards = subagent_card_positions(view);
    assert_eq!(cards.len(), 1, "the live card is kept, not dropped");
    assert_eq!(
        cards[0],
        view.blocks.len() - 1,
        "clear-context still appends the carried card at the very end"
    );
    let tail = view
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::User { .. }))
        .expect("tail prompt replayed");
    assert!(tail < cards[0], "the card lands below the retained tail");
    assert_eq!(view.subagents_total as usize, cards.len());
    assert_eq!(view.subagents_running, 1);
}

/// Persisted child log (`/task` switch, resume, parent rebuild): the replayed
/// `SubagentStart` card survives the replayed `TranscriptReset` the same way.
#[tokio::test]
async fn child_replay_keeps_grandchild_cards_across_the_folded_reset() {
    let folded = vec![
        summary_message("s1", "folded history"),
        spawning_message("a1", "g1"),
        Message::user("u2", "tail prompt"),
    ];
    let events = vec![
        SessionEvent::SubagentStart {
            id: "g1".into(),
            kind: "explore".into(),
            prompt: "scan".into(),
            child_session_id: "c1-g1".into(),
        },
        SessionEvent::TextDelta("old work".into()),
        SessionEvent::TranscriptReset(folded),
        SessionEvent::TextDelta("continued work".into()),
    ];
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::with_events(events));
    let task = task_record(SubagentStatus::Completed, Some("done"), Some(true));
    let block = build_subagent_block(&task, &store).await;
    let view = child_view(&block);

    assert!(
        matches!(view.blocks.first(), Some(ChatBlock::Compaction { .. })),
        "summary stays the head"
    );
    assert_eq!(
        subagent_card_positions(view).len(),
        1,
        "grandchild card survives the replayed reset"
    );
    assert_eq!(view.subagents_total, 1);
    let text = flattened(view);
    assert!(!text.contains("old work"));
    assert!(text.contains("tail prompt"));
    assert!(text.contains("continued work"));
}

/// `subagents_collapsed` / `live_collapsed` are the user's sticky disclosure
/// choices (see `ChatView`): a reset rebuild — nested store-free fold, the
/// parent's store-aware rebuild, or the fold reached through `apply` — must
/// carry them instead of re-expanding what the user folded.
#[test]
fn store_free_rebuild_keeps_sticky_disclosure_choices() {
    let mut view = ChatView {
        subagents_collapsed: true,
        live_collapsed: true,
        ..Default::default()
    };
    super::rebuild_view_from_messages(&mut view, &[summary_message("s1", "folded history")]);
    assert!(
        view.subagents_collapsed,
        "subagent groups stay folded across a reset"
    );
    assert!(
        view.live_collapsed,
        "the live region stays collapsed across a reset"
    );

    let mut expanded = ChatView::default();
    expanded.apply(&SessionEvent::TranscriptReset(vec![Message::user(
        "u1",
        "retained tail",
    )]));
    assert!(!expanded.subagents_collapsed && !expanded.live_collapsed);
}

/// The parent's store-aware rebuild carries the same sticky choices.
#[tokio::test]
async fn store_aware_rebuild_keeps_sticky_disclosure_choices() {
    let store: Arc<dyn opencoder_store::Store> =
        Arc::new(opencoder_store::TursoStore::open_memory().await.unwrap());
    let mut chat = ChatView {
        subagents_collapsed: true,
        live_collapsed: true,
        ..Default::default()
    };
    super::rebuild_after_reset(
        &mut chat,
        &[Message::user("u1", "retained tail")],
        &store,
        "sess-disclosure",
    )
    .await;
    assert!(
        chat.subagents_collapsed,
        "subagent groups stay folded across the parent rebuild"
    );
    assert!(
        chat.live_collapsed,
        "the live region stays collapsed across the parent rebuild"
    );
}
