//! Integration test for subagent block reconstruction on session resume.
//!
//! Verifies that `replay_into_chat` rebuilds `ChatBlock::Subagent` blocks
//! from persisted `subagent_tasks` records — including correct status/summary
//! and a non-empty child view reconstructed from stored events.

use std::sync::Arc;

use opencoder_core::{ContentBlock, Message};
use opencoder_session::SessionEvent;
use opencoder_store::{
    EventKind, SessionEventRecord, SessionMeta, Store, SubagentStatus, SubagentTaskRecord,
    TursoStore,
};
use opencoder_tui::chat::ChatBlock;
use opencoder_tui::session_ui::replay_into_chat;
use tempfile::TempDir;

async fn fresh() -> (TempDir, Arc<TursoStore>) {
    let dir = tempfile::tempdir().unwrap();
    let store = TursoStore::open(dir.path().join("test.db")).await.unwrap();
    (dir, Arc::new(store))
}

async fn make_session(store: &TursoStore, id: &str) {
    let meta = SessionMeta {
        id: id.to_string(),
        title: Some(format!("title-{id}")),
        agent: Some("act".into()),
        model: Some("m".into()),

        workdir_hash: None,
        created_at: 1000,
        updated_at: 1000,
        summary: None,
        summary_seq: None,
        summary_images: vec![],
        handoff_seq: None,
        handoff_plan: None,
        skill: None,
        task_type: None,
        requirement: None,
        kind: None,
    };
    store.create_session(&meta).await.unwrap();
}

fn child_event(
    session_id: &str,
    ev: &SessionEvent,
    kind: EventKind,
    ts: i64,
) -> SessionEventRecord {
    SessionEventRecord {
        session_id: session_id.to_string(),
        kind,
        // Child events are double-encoded: Value::String(json_string).
        payload: serde_json::Value::String(serde_json::to_string(ev).unwrap()),
        ts,
        seq: None,
        sse_kind: None,
    }
}

fn running_task(
    task_id: &str,
    parent: &str,
    child: &str,
    parent_msg_id: &str,
    agent: &str,
    prompt: &str,
    started_at: i64,
) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: task_id.into(),
        name: None,
        parent_session_id: parent.into(),
        child_session_id: child.into(),
        parent_message_id: Some(parent_msg_id.into()),
        agent: agent.into(),
        prompt: prompt.into(),
        result: None,
        status: SubagentStatus::Running,
        ok: None,
        started_at,
        completed_at: None,
    }
}

#[tokio::test]
async fn replay_reconstructs_subagent_blocks_with_status_and_child_view() {
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    make_session(&store, "child-ok").await;
    make_session(&store, "child-fail").await;

    // Parent messages: user asks, assistant responds (id "a1").
    let user_msg = Message::user("u1", "do the thing");
    let mut asst_msg = Message::assistant("a1");
    asst_msg
        .blocks
        .push(ContentBlock::text("delegating to subagents"));
    store.append_message("parent", &user_msg).await.unwrap();
    store.append_message("parent", &asst_msg).await.unwrap();

    // Subagent task 1: create as Running, then complete successfully.
    store
        .create_subagent_task(&running_task(
            "task-ok",
            "parent",
            "child-ok",
            "a1",
            "explore",
            "find all TODOs",
            1100,
        ))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent", "task-ok", "found 5 TODOs", true)
        .await
        .unwrap();

    // Subagent task 2: create as Running, then fail.
    store
        .create_subagent_task(&running_task(
            "task-fail",
            "parent",
            "child-fail",
            "a1",
            "build",
            "run the build",
            1101,
        ))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent", "task-fail", "build failed", false)
        .await
        .unwrap();

    // Persist child events so the child views can be reconstructed via
    // event replay (the primary path).
    store
        .append_event(&child_event(
            "child-ok",
            &SessionEvent::TextDelta("child ok text".into()),
            EventKind::TextDelta,
            2000,
        ))
        .await
        .unwrap();
    store
        .append_event(&child_event(
            "child-ok",
            &SessionEvent::Done,
            EventKind::Done,
            2001,
        ))
        .await
        .unwrap();
    store
        .append_event(&child_event(
            "child-fail",
            &SessionEvent::TextDelta("child fail text".into()),
            EventKind::TextDelta,
            2000,
        ))
        .await
        .unwrap();
    store
        .append_event(&child_event(
            "child-fail",
            &SessionEvent::Done,
            EventKind::Done,
            2001,
        ))
        .await
        .unwrap();

    // Rebuild the chat view.
    let messages = store.load_messages("parent").await.unwrap();
    let store_arc: Arc<dyn Store> = store.clone();
    let chat = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;

    // Collect subagent blocks.
    let subagent_blocks: Vec<&ChatBlock> = chat
        .blocks
        .iter()
        .filter(|b| matches!(b, ChatBlock::Subagent { .. }))
        .collect();
    assert_eq!(
        subagent_blocks.len(),
        2,
        "should have 2 subagent blocks interleaved after the assistant message"
    );

    // Verify the completed subagent.
    let ok_block = subagent_blocks
        .iter()
        .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-ok"))
        .expect("task-ok block should exist");
    if let ChatBlock::Subagent {
        done,
        ok,
        summary,
        view,
        kind,
        prompt,
        child_session_id,
        ..
    } = ok_block
    {
        assert!(*done, "completed subagent should be done");
        assert!(*ok, "completed subagent should be ok");
        assert_eq!(summary, "found 5 TODOs");
        assert_eq!(kind, "explore");
        assert!(prompt.contains("find all TODOs"));
        assert_eq!(child_session_id, "child-ok");
        assert!(
            !view.blocks.is_empty(),
            "child view should have blocks from events"
        );
    }

    // Verify the failed subagent.
    let fail_block = subagent_blocks
        .iter()
        .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-fail"))
        .expect("task-fail block should exist");
    if let ChatBlock::Subagent {
        done,
        ok,
        summary,
        view,
        kind,
        ..
    } = fail_block
    {
        assert!(*done, "failed subagent should be done");
        assert!(!*ok, "failed subagent should not be ok");
        assert_eq!(summary, "build failed");
        assert_eq!(kind, "build");
        assert!(
            !view.blocks.is_empty(),
            "child view should have blocks from events"
        );
    }

    // Verify interleaving: subagent blocks should come after the Assistant block.
    let asst_idx = chat
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::Assistant { .. }))
        .expect("should have an Assistant block");
    let first_sub_idx = chat
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::Subagent { .. }))
        .expect("should have a Subagent block");
    assert!(
        first_sub_idx > asst_idx,
        "subagent blocks should be interleaved after the assistant message"
    );
}

#[tokio::test]
async fn replay_falls_back_to_message_replay_when_no_events() {
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    make_session(&store, "child-noev").await;

    let user_msg = Message::user("u1", "do it");
    let mut asst_msg = Message::assistant("a1");
    asst_msg.blocks.push(ContentBlock::text("delegating"));
    store.append_message("parent", &user_msg).await.unwrap();
    store.append_message("parent", &asst_msg).await.unwrap();

    // Child has messages but no events — tests the fallback path.
    let mut child_asst = Message::assistant("c1");
    child_asst
        .blocks
        .push(ContentBlock::text("child result text"));
    store
        .append_message("child-noev", &child_asst)
        .await
        .unwrap();

    store
        .create_subagent_task(&running_task(
            "task-noev",
            "parent",
            "child-noev",
            "a1",
            "explore",
            "do something",
            1100,
        ))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent", "task-noev", "done", true)
        .await
        .unwrap();

    let messages = store.load_messages("parent").await.unwrap();
    let store_arc: Arc<dyn Store> = store.clone();
    let chat = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;

    let sub = chat
        .blocks
        .iter()
        .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-noev"))
        .expect("should have the subagent block");

    if let ChatBlock::Subagent { view, .. } = sub {
        assert!(
            !view.blocks.is_empty(),
            "child view should be rebuilt from messages as fallback"
        );
    }
}

#[tokio::test]
async fn replay_shows_interrupted_for_running_subagent() {
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    make_session(&store, "child-run").await;

    let user_msg = Message::user("u1", "do it");
    let mut asst_msg = Message::assistant("a1");
    asst_msg.blocks.push(ContentBlock::text("delegating"));
    store.append_message("parent", &user_msg).await.unwrap();
    store.append_message("parent", &asst_msg).await.unwrap();

    // A subagent still in Running status (interrupted by process exit).
    // Do NOT call complete_subagent_task — leave it Running.
    store
        .create_subagent_task(&running_task(
            "task-run",
            "parent",
            "child-run",
            "a1",
            "explore",
            "long running task",
            1100,
        ))
        .await
        .unwrap();

    let messages = store.load_messages("parent").await.unwrap();
    let store_arc: Arc<dyn Store> = store.clone();
    let chat = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;

    let sub = chat
        .blocks
        .iter()
        .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-run"))
        .expect("should have the subagent block");

    if let ChatBlock::Subagent {
        done, ok, summary, ..
    } = sub
    {
        assert!(*done, "interrupted subagent should display as done");
        assert!(!*ok, "interrupted subagent should display as failed");
        assert_eq!(summary, "(interrupted)");
    }
}

/// Regression test for the stale-snapshot bug: when a subagent completes in
/// the store *after* the first replay, a second `replay_into_chat` call must
/// reflect the updated status, summary, and done flag. This mirrors the
/// `/task` switch-back path where the TUI now always replays from store
/// instead of reusing a cached snapshot.
#[tokio::test]
async fn replay_refreshes_status_after_subagent_completes() {
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    make_session(&store, "child-refresh").await;

    let user_msg = Message::user("u1", "do it");
    let mut asst_msg = Message::assistant("a1");
    asst_msg.blocks.push(ContentBlock::text("delegating"));
    store.append_message("parent", &user_msg).await.unwrap();
    store.append_message("parent", &asst_msg).await.unwrap();

    // Subagent starts in Running status.
    store
        .create_subagent_task(&running_task(
            "task-refresh",
            "parent",
            "child-refresh",
            "a1",
            "build",
            "run tests and build",
            1100,
        ))
        .await
        .unwrap();

    // Seed child events.
    store
        .append_event(&child_event(
            "child-refresh",
            &SessionEvent::TextDelta("working on it".into()),
            EventKind::TextDelta,
            2000,
        ))
        .await
        .unwrap();

    let messages = store.load_messages("parent").await.unwrap();
    let store_arc: Arc<dyn Store> = store.clone();

    // First replay — subagent is still Running → shows "(interrupted)".
    let chat1 = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;
    {
        let sub = chat1
            .blocks
            .iter()
            .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-refresh"))
            .expect("should have the subagent block");
        if let ChatBlock::Subagent {
            done, ok, summary, ..
        } = sub
        {
            assert!(
                *done,
                "running subagent should display as done (interrupted)"
            );
            assert!(!*ok, "running subagent should display as failed");
            assert_eq!(summary, "(interrupted)");
        }
    }

    // Subagent completes in the store *after* the first replay.
    store
        .complete_subagent_task("parent", "task-refresh", "all 42 tests passed", true)
        .await
        .unwrap();
    store
        .append_event(&child_event(
            "child-refresh",
            &SessionEvent::Done,
            EventKind::Done,
            2001,
        ))
        .await
        .unwrap();

    // Second replay — must reflect the updated Completed status.
    let messages2 = store.load_messages("parent").await.unwrap();
    let chat2 = replay_into_chat("act", &messages2, &store_arc, "parent", 0).await;
    {
        let sub = chat2
            .blocks
            .iter()
            .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-refresh"))
            .expect("should still have the subagent block");
        if let ChatBlock::Subagent {
            done,
            ok,
            summary,
            view,
            ..
        } = sub
        {
            assert!(*done, "completed subagent should be done");
            assert!(*ok, "completed subagent should be ok");
            assert_eq!(summary, "all 42 tests passed");
            assert!(
                !view.blocks.is_empty(),
                "child view should have blocks from events"
            );
        }
    }
}

/// Compacting rebuild (`[summary, retained tail...]`): a record whose
/// spawning message the fold removed used to be dropped silently (it sat in
/// `tasks_by_parent` under an id no message carries). It is now kept ABOVE
/// the Compaction block, in `started_at` order together with the parent-less
/// records — the order the live finalize shows — while a record whose parent
/// message survived the fold still interleaves right under that message.
#[tokio::test]
async fn replay_keeps_detached_subagent_records_above_the_compaction_block() {
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    for child in ["child-attached", "child-missing", "child-orphan"] {
        make_session(&store, child).await;
        // A fixed spend per child: the parent total must count each card
        // exactly once.
        store
            .append_event(&child_event(
                child,
                &SessionEvent::LlmUsage {
                    total_tokens: 70,
                    input_tokens: 60,
                    output_tokens: 10,
                },
                EventKind::Step,
                2000,
            ))
            .await
            .unwrap();
    }

    // Folded transcript: `[summary, retained tail user, retained tail assistant]`.
    let mut summary = Message::user(
        "u-summary",
        format!(
            "{}\nfolded: earlier work",
            opencoder_session::compaction::SUMMARY_PREFIX
        ),
    );
    summary.synthetic = true;
    let mut tail_asst = Message::assistant("a-tail");
    tail_asst.blocks.push(ContentBlock::text("kept going"));
    let messages = vec![summary, Message::user("u-tail", "tail prompt"), tail_asst];

    // (a) parent message still in the transcript: interleaves under it.
    store
        .create_subagent_task(&running_task(
            "task-attached",
            "parent",
            "child-attached",
            "a-tail",
            "explore",
            "attached",
            1100,
        ))
        .await
        .unwrap();
    // (b) parent message "a-folded" is NOT in the transcript.
    store
        .create_subagent_task(&running_task(
            "task-missing",
            "parent",
            "child-missing",
            "a-folded",
            "explore",
            "folded away",
            1101,
        ))
        .await
        .unwrap();
    // (c) no parent at all.
    let mut orphan = running_task(
        "task-orphan",
        "parent",
        "child-orphan",
        "unused",
        "explore",
        "no parent",
        1102,
    );
    orphan.parent_message_id = None;
    store.create_subagent_task(&orphan).await.unwrap();

    let store_arc: Arc<dyn Store> = store.clone();
    let chat = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;

    let position = |id: &str| {
        chat.blocks
            .iter()
            .position(|b| matches!(b, ChatBlock::Subagent { id: bid, .. } if bid == id))
            .unwrap_or_else(|| panic!("subagent block {id} must exist"))
    };
    let compaction_index = chat
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::Compaction { .. }))
        .expect("the folded transcript renders its Compaction block");
    let missing = position("task-missing");
    let orphan = position("task-orphan");
    let attached = position("task-attached");
    let tail_user = chat
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::User { .. }))
        .expect("retained tail user prompt replayed");

    // Detached records sit ABOVE the Compaction block, started_at order.
    assert!(
        missing < orphan && orphan < compaction_index,
        "detached records above the Compaction block in started_at order: missing {missing}, orphan {orphan}, Compaction {compaction_index}"
    );
    // The attached record hangs on its surviving parent: below the Compaction
    // block, directly after the retained tail assistant's Say.
    assert!(
        compaction_index < tail_user && tail_user < attached,
        "attached record stays under its parent message below the fold: Compaction {compaction_index}, tail user {tail_user}, attached {attached}"
    );
    let say = chat.blocks[..attached]
        .iter()
        .rposition(|b| !matches!(b, ChatBlock::Marker(_)))
        .expect("the tail assistant Say precedes the attached record");
    assert!(
        matches!(chat.blocks[say], ChatBlock::Assistant { .. }),
        "the attached card directly follows the tail assistant's block"
    );
    // Each card pushed exactly once: three child spends, no double count.
    let subagent_cards = chat
        .blocks
        .iter()
        .filter(|b| matches!(b, ChatBlock::Subagent { .. }))
        .count();
    assert_eq!(subagent_cards, 3, "each record renders exactly one card");
    assert_eq!(chat.tokens_total, 3 * 70, "one child spend per card");
}

/// A persisted task `result` is the full text (multi-line, kilobytes). The
/// replayed card's summary must be ONE bounded row — the same shape as the
/// live `SubagentEnd` preview — so every card of a resumed transcript renders
/// as a single line (`opencoder-tui` keeps the budget in
/// `chat::SUBAGENT_SUMMARY_COLS`, 120 display columns).
#[tokio::test]
async fn replay_bounds_a_long_multiline_result_to_one_summary_row() {
    use unicode_width::UnicodeWidthStr;
    const SUMMARY_COLS: usize = 120;
    let (_dir, store) = fresh().await;
    make_session(&store, "parent").await;
    make_session(&store, "child-long").await;
    let mut asst_msg = Message::assistant("a1");
    asst_msg.blocks.push(ContentBlock::text("delegating"));
    store
        .append_message("parent", &Message::user("u1", "go"))
        .await
        .unwrap();
    store.append_message("parent", &asst_msg).await.unwrap();
    store
        .create_subagent_task(&running_task(
            "task-long",
            "parent",
            "child-long",
            "a1",
            "explore",
            "scan",
            1200,
        ))
        .await
        .unwrap();
    store
        .complete_subagent_task(
            "parent",
            "task-long",
            &format!("head of the result\n{}", "y".repeat(500)),
            true,
        )
        .await
        .unwrap();

    let messages = store.load_messages("parent").await.unwrap();
    let store_arc: Arc<dyn Store> = store.clone();
    let chat = replay_into_chat("act", &messages, &store_arc, "parent", 0).await;
    let Some(ChatBlock::Subagent { summary, .. }) = chat
        .blocks
        .iter()
        .find(|b| matches!(b, ChatBlock::Subagent { id, .. } if id == "task-long"))
    else {
        panic!("task-long block should exist");
    };
    assert!(!summary.contains('\n'), "one row: {summary:?}");
    assert!(summary.width() <= SUMMARY_COLS, "{summary:?}");
    assert!(
        summary.ends_with('\u{2026}'),
        "trimmed with an ellipsis: {summary:?}"
    );
    assert!(summary.starts_with("head of the result"), "{summary:?}");
}
