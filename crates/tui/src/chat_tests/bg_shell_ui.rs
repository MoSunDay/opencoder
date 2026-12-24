//! Tests for TUI background-shell (`ChatBlock::BgShell`) lifecycle, line
//! accounting parity, compaction auto-fold above summary, and replay split.

use std::sync::Arc;

use opencoder_core::Message;
use opencoder_session::SessionEvent;
use opencoder_store::{BgShellRecord, BgShellStatus, SessionMeta, Store, TursoStore};

use super::line_accounting::assert_line_accounting_matches;
use super::*;

fn line_strings(view: &ChatView) -> Vec<String> {
    view.flatten_with(0, 5_000)
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

fn summary_message(summary: &str, created_at: i64) -> Message {
    let mut m = Message::user(
        "u-summary",
        format!(
            "{}\n{summary}",
            opencoder_session::compaction::SUMMARY_PREFIX
        ),
    );
    m.synthetic = true;
    m.created_at = created_at;
    m
}

#[test]
fn bg_shell_start_end_dedup_and_orphan_reconcile() {
    let mut view = ChatView::default();
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_01".into(),
        command: "cargo test --workspace".into(),
        workdir: "/tmp".into(),
        pid: 1001,
        output_path: "/tmp/bg_01.log".into(),
        started_at_ms: 1_000,
    });
    // Duplicate start with same id must not double count.
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_01".into(),
        command: "cargo test --workspace".into(),
        workdir: "/tmp".into(),
        pid: 1001,
        output_path: "/tmp/bg_01.log".into(),
        started_at_ms: 1_000,
    });
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_02".into(),
        command: "sleep 30".into(),
        workdir: "/tmp".into(),
        pid: 1002,
        output_path: "/tmp/bg_02.log".into(),
        started_at_ms: 1_500,
    });
    assert_eq!(view.bg_shells_running, 2);
    assert_eq!(view.bg_shells_total, 2);
    assert_eq!(view.active_background_count(), 2);
    assert!(view.has_live_background());
    assert_line_accounting_matches(&view);

    view.apply(&SessionEvent::BgShellEnd {
        id: "bg_01".into(),
        ok: true,
        cancelled: false,
        exit_code: Some(0),
        summary: "all green".into(),
        completed_at_ms: 3_500,
    });
    assert_eq!(view.bg_shells_running, 1);
    assert_eq!(view.active_background_count(), 1);
    let rendered = line_strings(&view).join("\n");
    assert!(rendered.contains("[bg_01]"), "got: {rendered}");
    assert!(rendered.contains("exit 0"), "got: {rendered}");
    assert!(rendered.contains("all green"), "got: {rendered}");
    assert!(rendered.contains("[bg_02]") && rendered.contains("running"));
    assert_line_accounting_matches(&view);

    // Terminal Done must reconcile orphaned bg_02 and zero counter.
    view.apply(&SessionEvent::Done);
    assert_eq!(view.bg_shells_running, 0);
    assert!(!view.has_live_background());
    let after_done = line_strings(&view).join("\n");
    assert!(after_done.contains("cancelled"), "got: {after_done}");
    assert_line_accounting_matches(&view);
}

#[test]
fn bg_shell_compaction_auto_folds_above_and_keeps_below_expanded() {
    let mut view = ChatView::default();
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_pre_1".into(),
        command: "echo pre1".into(),
        workdir: "/tmp".into(),
        pid: 2001,
        output_path: "/tmp/bg_pre_1.log".into(),
        started_at_ms: 1_000,
    });
    view.apply(&SessionEvent::BgShellEnd {
        id: "bg_pre_1".into(),
        ok: true,
        cancelled: false,
        exit_code: Some(0),
        summary: "pre1 ok".into(),
        completed_at_ms: 2_000,
    });
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_pre_2".into(),
        command: "echo pre2".into(),
        workdir: "/tmp".into(),
        pid: 2002,
        output_path: "/tmp/bg_pre_2.log".into(),
        started_at_ms: 2_100,
    });
    view.apply(&SessionEvent::BgShellEnd {
        id: "bg_pre_2".into(),
        ok: false,
        cancelled: false,
        exit_code: Some(1),
        summary: "pre2 fail".into(),
        completed_at_ms: 2_500,
    });
    assert_line_accounting_matches(&view);

    // Compaction lands: pre-compaction bg shells auto-fold to one header row.
    view.apply(&SessionEvent::Compaction("summary body".into()));
    assert!(view.subagents_auto_folded);
    let collapsed_lines = line_strings(&view);
    let collapsed_text = collapsed_lines.join("\n");
    assert!(
        collapsed_text.contains("\u{25b8} bg shells"),
        "expected collapsed bg shells header, got:\n{collapsed_text}"
    );
    assert!(
        !collapsed_text.contains("[bg_pre_1]") && !collapsed_text.contains("[bg_pre_2]"),
        "pre-compaction bg shells must stay hidden while auto-folded:\n{collapsed_text}"
    );
    assert_line_accounting_matches(&view);

    // A new bg shell started AFTER Compaction stays expanded below the summary.
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_post_1".into(),
        command: "cargo check".into(),
        workdir: "/tmp".into(),
        pid: 2003,
        output_path: "/tmp/bg_post_1.log".into(),
        started_at_ms: 3_000,
    });
    let after_post = line_strings(&view).join("\n");
    assert!(
        after_post.contains("\u{25b8} bg shells"),
        "got:\n{after_post}"
    );
    assert!(
        after_post.contains("[bg_post_1]") && after_post.contains("cargo check"),
        "post-compaction bg shell must stay expanded:\n{after_post}"
    );
    assert!(!after_post.contains("[bg_pre_1]"));
    assert_line_accounting_matches(&view);

    // User disclosure toggle clears auto-fold and expands pre-compaction rows.
    view.toggle_subagents();
    let expanded_text = line_strings(&view).join("\n");
    assert!(expanded_text.contains("[bg_pre_1]"));
    assert!(expanded_text.contains("[bg_pre_2]"));
    assert!(expanded_text.contains("[bg_post_1]"));
    assert_line_accounting_matches(&view);
}

#[test]
fn bg_shell_rebuild_view_from_messages_carries_and_auto_folds() {
    let mut view = ChatView::default();
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_carried".into(),
        command: "make build".into(),
        workdir: "/tmp".into(),
        pid: 3001,
        output_path: "/tmp/bg_carried.log".into(),
        started_at_ms: 1_000,
    });
    assert_eq!(view.bg_shells_running, 1);

    let msgs = vec![summary_message("compacted history", 2_000)];
    crate::session_ui::rebuild_view_from_messages(&mut view, &msgs);

    assert!(view.subagents_auto_folded);
    assert_eq!(
        view.bg_shells_running, 1,
        "running counter must survive reset"
    );
    assert_eq!(view.bg_shells_total, 1, "total counter must survive reset");
    let text = line_strings(&view).join("\n");
    assert!(text.contains("\u{25b8} bg shells"), "got:\n{text}");
    assert!(
        !text.contains("[bg_carried]"),
        "pre-compaction block folded"
    );
    assert_line_accounting_matches(&view);

    // Post-compaction launch renders expanded below Compaction.
    view.apply(&SessionEvent::BgShellStart {
        id: "bg_after".into(),
        command: "echo post".into(),
        workdir: "/tmp".into(),
        pid: 3002,
        output_path: "/tmp/bg_after.log".into(),
        started_at_ms: 3_000,
    });
    let text2 = line_strings(&view).join("\n");
    assert!(text2.contains("[bg_after]"), "got:\n{text2}");
    assert_line_accounting_matches(&view);
}

#[tokio::test]
async fn bg_shell_store_replay_splits_pre_and_post_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::from(
        TursoStore::open(dir.path().join("replay_bg.db"))
            .await
            .unwrap(),
    );
    let sid = "s-replay-bg";
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            ..Default::default()
        })
        .await
        .unwrap();

    store
        .create_bg_shell(&BgShellRecord {
            bg_id: "bg_old".into(),
            session_id: sid.into(),
            command: "echo old".into(),
            workdir: "/tmp".into(),
            pid: 4001,
            status: BgShellStatus::Completed,
            exit_code: Some(0),
            output_path: "/tmp/bg_old.log".into(),
            started_at: 1_000,
            completed_at: Some(1_500),
            summary: Some("old ok".into()),
        })
        .await
        .unwrap();
    store
        .create_bg_shell(&BgShellRecord {
            bg_id: "bg_new".into(),
            session_id: sid.into(),
            command: "echo new".into(),
            workdir: "/tmp".into(),
            pid: 4002,
            status: BgShellStatus::Running,
            exit_code: None,
            output_path: "/tmp/bg_new.log".into(),
            started_at: 3_000,
            completed_at: None,
            summary: None,
        })
        .await
        .unwrap();

    let msgs = vec![summary_message("folded summary", 2_000)];
    let replayed = crate::session_ui::replay_into_chat("act", &msgs, &store, sid, 0).await;
    assert_eq!(replayed.bg_shells_total, 2);
    assert_eq!(replayed.bg_shells_running, 1);
    assert!(replayed.subagents_auto_folded);

    let comp_pos = replayed
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::Compaction { .. }))
        .expect("compaction block");
    let old_pos = replayed
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::BgShell { id, .. } if id == "bg_old"))
        .expect("pre-compaction bg_old");
    let new_pos = replayed
        .blocks
        .iter()
        .position(|b| matches!(b, ChatBlock::BgShell { id, .. } if id == "bg_new"))
        .expect("post-compaction bg_new");
    assert!(old_pos < comp_pos, "bg_old must sit above Compaction");
    assert!(new_pos > comp_pos, "bg_new must sit below Compaction");

    let text = line_strings(&replayed).join("\n");
    assert!(text.contains("\u{25b8} bg shells"), "got:\n{text}");
    assert!(!text.contains("[bg_old]"), "bg_old folded above summary");
    assert!(
        text.contains("[bg_new]"),
        "bg_new stays expanded below summary"
    );
    assert_line_accounting_matches(&replayed);
}
