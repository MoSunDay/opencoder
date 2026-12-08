//! Unit tests for `build_subagent_block` status -> Subagent-block mapping.
//! Kept in a child module file so `session_ui.rs` stays within the 800-line
//! budget while retaining access to the module-private builder.

use super::subagent_blocks::build_subagent_block;
use crate::chat::ChatBlock;
use opencoder_core::Message;
use opencoder_store::{SubagentStatus, SubagentTaskRecord};
use std::sync::Arc;

// ── build_subagent_block status mapping ───────────────────────────────

/// Store stub for `build_subagent_block`: carries a fixed child event log
/// (empty by default → reconstructed child `ChatView` is empty) and no
/// message rows. Everything else panics — the block builder only reads the
/// child's transcript.
pub(super) struct EmptyChildStore {
    pub(super) events: Vec<opencoder_store::SessionEventRecord>,
}

impl EmptyChildStore {
    pub(super) fn new() -> Self {
        Self { events: Vec::new() }
    }

    /// Stub carrying serialized `SessionEvent`s under the child session id,
    /// the shape `reconstruct_child_view` replays via `events_after`.
    /// `kind` is display-only for replay (payload is the source of truth);
    /// a coarse mapping keeps the stub honest without a full event taxonomy.
    pub(super) fn with_events(evs: Vec<opencoder_session::SessionEvent>) -> Self {
        fn coarse_kind(ev: &opencoder_session::SessionEvent) -> opencoder_store::EventKind {
            use opencoder_session::SessionEvent;
            match ev {
                SessionEvent::TextDelta(_) => opencoder_store::EventKind::TextDelta,
                SessionEvent::ToolStart { .. } => opencoder_store::EventKind::ToolStart,
                SessionEvent::ToolEnd { .. } => opencoder_store::EventKind::ToolEnd,
                SessionEvent::Done => opencoder_store::EventKind::Done,
                _ => opencoder_store::EventKind::Step,
            }
        }
        Self {
            events: evs
                .iter()
                .map(|ev| opencoder_store::SessionEventRecord {
                    session_id: "child-1".into(),
                    kind: coarse_kind(ev),
                    payload: serde_json::to_value(ev).expect("event serializes"),
                    ts: 0,
                    seq: None,
                    sse_kind: None,
                })
                .collect(),
        }
    }
}

impl Default for EmptyChildStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl opencoder_store::Store for EmptyChildStore {
    fn backend_name(&self) -> &'static str {
        "empty-child-stub"
    }
    async fn load_messages(&self, _: &str) -> anyhow::Result<Vec<Message>> {
        Ok(Vec::new())
    }
    async fn events_after(
        &self,
        _: &str,
        _: i64,
    ) -> anyhow::Result<Vec<opencoder_store::SessionEventRecord>> {
        Ok(self.events.clone())
    }
    async fn create_session(&self, _: &opencoder_store::SessionMeta) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn get_session(&self, _: &str) -> anyhow::Result<Option<opencoder_store::SessionMeta>> {
        unimplemented!()
    }
    async fn list_sessions(
        &self,
        _: &opencoder_store::SessionFilter,
    ) -> anyhow::Result<Vec<opencoder_store::SessionListItem>> {
        unimplemented!()
    }
    async fn update_session(
        &self,
        _: &str,
        _: &opencoder_store::SessionPatch,
    ) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn delete_session(&self, _: &str) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn clear_other_sessions(&self, _: &str) -> anyhow::Result<u64> {
        unimplemented!()
    }
    async fn append_message(&self, _: &str, _: &Message) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn append_messages(&self, _: &str, _: &[Message]) -> anyhow::Result<Vec<i64>> {
        unimplemented!()
    }
    async fn last_message_seq(&self, _: &str) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn admit_input(&self, _: &opencoder_store::SessionInput) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn pending_inputs(
        &self,
        _: &str,
        _: opencoder_store::Delivery,
    ) -> anyhow::Result<Vec<opencoder_store::SessionInput>> {
        unimplemented!()
    }
    async fn promote_inputs(
        &self,
        _: &str,
        _: i64,
        _: opencoder_store::Delivery,
    ) -> anyhow::Result<Vec<i64>> {
        unimplemented!()
    }
    async fn promote_next_queued(&self, _: &str) -> anyhow::Result<Option<i64>> {
        unimplemented!()
    }
    async fn claim_next_queue(
        &self,
        _: &str,
    ) -> anyhow::Result<Option<(i64, opencoder_store::SessionInput)>> {
        unimplemented!()
    }
    async fn delete_input(&self, _: i64) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn swap_input_order(&self, _: &str, _: i64, _: i64) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn append_events(
        &self,
        _: &[opencoder_store::SessionEventRecord],
    ) -> anyhow::Result<Vec<i64>> {
        unimplemented!()
    }
    async fn last_event_seq(&self, _: &str) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn create_subagent_task(
        &self,
        _: &opencoder_store::SubagentTaskRecord,
    ) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn complete_subagent_task(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: bool,
    ) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn list_subagent_tasks(
        &self,
        _: &str,
    ) -> anyhow::Result<Vec<opencoder_store::SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn get_subagent_task(
        &self,
        _: &str,
    ) -> anyhow::Result<Option<opencoder_store::SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn cancel_subagent_task(&self, _: &str, _: &str) -> anyhow::Result<()> {
        unimplemented!()
    }
}

pub(super) fn task_record(
    status: SubagentStatus,
    result: Option<&str>,
    ok: Option<bool>,
) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: "task-1".into(),
        name: None,
        parent_session_id: "parent".into(),
        child_session_id: "child-1".into(),
        parent_message_id: Some("a1".into()),
        agent: "explore".into(),
        prompt: "explore the codebase".into(),
        result: result.map(str::to_string),
        status,
        ok,
        started_at: 0,
        completed_at: Some(0),
    }
}

#[tokio::test]
async fn subagent_block_completed_maps_to_done() {
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let task = task_record(SubagentStatus::Completed, Some("all done"), Some(true));
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent {
            done,
            ok,
            cancelled,
            summary,
            ..
        } => {
            assert!(done, "Completed task must render as done");
            assert!(ok);
            assert!(!cancelled);
            assert_eq!(summary, "all done");
        }
        other => panic!("expected Subagent block, got {other:?}"),
    }
}

#[tokio::test]
async fn subagent_block_cancelled_maps_to_cancelled_marker() {
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let task = task_record(SubagentStatus::Cancelled, None, None);
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent {
            done,
            ok,
            cancelled,
            summary,
            ..
        } => {
            assert!(done, "Cancelled task renders as a terminal block");
            assert!(!ok);
            assert!(cancelled, "Cancelled task must set the cancelled flag");
            assert_eq!(summary, "(cancelled)");
        }
        other => panic!("expected Subagent block, got {other:?}"),
    }
}

#[tokio::test]
async fn subagent_block_failed_maps_to_failed() {
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let task = task_record(SubagentStatus::Failed, Some("boom"), Some(false));
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent {
            done,
            ok,
            cancelled,
            summary,
            ..
        } => {
            assert!(done);
            assert!(!ok);
            assert!(!cancelled);
            assert_eq!(summary, "boom");
        }
        other => panic!("expected Subagent block, got {other:?}"),
    }
}

#[tokio::test]
async fn subagent_block_running_maps_to_interrupted() {
    // A Running row can only survive into the store when replay was cut
    // short (e.g. resume cancel token fired mid-replay); the rebuild must
    // still produce a terminal block rather than a dangling spinner.
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let task = task_record(SubagentStatus::Running, None, None);
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent {
            done,
            ok,
            cancelled,
            summary,
            ..
        } => {
            assert!(done);
            assert!(!ok);
            assert!(!cancelled);
            assert!(summary.contains("interrupted"));
        }
        other => panic!("expected Subagent block, got {other:?}"),
    }
}

#[tokio::test]
async fn replay_subagent_block_carries_duration_from_task() {
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let mut task = task_record(SubagentStatus::Completed, Some("done"), Some(true));
    task.started_at = 1_000_000;
    task.completed_at = Some(1_018_000);
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent {
            started_at_ms,
            elapsed_ms,
            ..
        } => {
            assert_eq!(started_at_ms, 1_000_000);
            assert_eq!(elapsed_ms, Some(18_000));
        }
        _ => panic!("expected Subagent block"),
    }
}

/// A child event log truncated MID-STREAM (crash / kill before the child's
/// round-terminal frames): the rebuilt child view must not resurrect an
/// open Say whose body would render raw markdown — the rebuild path lacks
/// the live `mark_subagent_done` repair, so `build_subagent_block` must
/// finalize the reconstructed view itself.
#[tokio::test]
async fn replay_truncated_child_log_seals_open_says() {
    use opencoder_session::SessionEvent;
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::with_events(vec![
        SessionEvent::LlmRoundStart { started_at_ms: 1 },
        SessionEvent::ReasoningDelta("think0 ".into()),
        SessionEvent::TextDelta("ans0 **bold0** tail\n".into()),
        // Resumed reasoning below the landed Say, then ANOTHER text — the
        // interleaved shape — and the log simply stops: no LlmRoundEnd,
        // no Done ever reached the store.
        SessionEvent::ReasoningDelta("think1 ".into()),
        SessionEvent::TextDelta("ans1 **bold1** tail\n".into()),
    ]));
    let task = task_record(SubagentStatus::Running, None, None);
    let block = build_subagent_block(&task, &store).await;
    match block {
        ChatBlock::Subagent { view, .. } => {
            assert!(
                !view
                    .blocks
                    .iter()
                    .any(|b| matches!(b, ChatBlock::Assistant { done: false, .. })),
                "truncated replay must seal every child Say: {:#?}",
                view.blocks
            );
            let flat: Vec<String> = view
                .flatten()
                .iter()
                .map(|l| l.spans.iter().map(|s| s.content.clone()).collect())
                .collect();
            assert!(
                !flat.iter().any(|l| l.contains("**")),
                "rebuilt child body must render markdown, got {flat:?}"
            );
        }
        other => panic!("expected Subagent block, got {other:?}"),
    }
}

/// A persisted `result` is the FULL task text (multi-line, kilobytes) — unlike
/// the live `SubagentEnd` preview. The replayed card's summary must be ONE
/// bounded row like the live one (no newline, at most `SUBAGENT_SUMMARY_COLS`
/// display columns, ellipsis when trimmed), or `collect_headers` /
/// `line_accounting` — which count a card as one row — drift from the render.
#[tokio::test]
async fn replayed_subagent_summary_is_one_bounded_line() {
    use crate::chat::SUBAGENT_SUMMARY_COLS;
    use unicode_width::UnicodeWidthStr;
    let store: Arc<dyn opencoder_store::Store> = Arc::new(EmptyChildStore::new());
    let long = format!("line one\nline two {}\r\nlast", "x".repeat(500));
    for (status, ok) in [
        (SubagentStatus::Completed, Some(true)),
        (SubagentStatus::Failed, None),
    ] {
        let task = task_record(status, Some(&long), ok);
        let ChatBlock::Subagent { summary, .. } = build_subagent_block(&task, &store).await else {
            panic!("expected Subagent block for {status:?}");
        };
        assert!(
            !summary.contains(['\n', '\r']),
            "{status:?}: summary must stay one row: {summary:?}"
        );
        assert!(
            summary.width() <= SUBAGENT_SUMMARY_COLS,
            "{status:?}: summary exceeds {SUBAGENT_SUMMARY_COLS} columns: {summary:?}"
        );
        assert!(
            summary.ends_with('\u{2026}'),
            "{status:?}: a trimmed summary carries an ellipsis: {summary:?}"
        );
        assert!(
            summary.starts_with("line one line two"),
            "{status:?}: the head of the result is kept: {summary:?}"
        );
    }
}
