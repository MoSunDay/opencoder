//! Shared test fixtures for the mouse-clipboard interaction tests: a
//! panicking `Store` stub, a body-only hit map, and a marker-based
//! `ChatView` builder so tests are independent of the markdown renderer.

use crate::app_helpers::*;
use crate::render::MouseHits;
use async_trait::async_trait;
use opencoder_core::Message;
use opencoder_session::SessionEvent;
use opencoder_store::{
    Delivery, SessionEventRecord, SessionFilter, SessionInput, SessionListItem, SessionMeta,
    SessionPatch, SubagentTaskRecord,
};
use ratatui::layout::Rect;

/// Minimal `Store` stub whose every method panics except `delete_input`,
/// which succeeds and records the deleted seq so queue-panel delete-path
/// tests can assert on it.
pub struct StubStore {
    /// Seqs successfully removed via `delete_input`, in call order.
    pub deleted: std::sync::Mutex<Vec<i64>>,
}

impl Default for StubStore {
    fn default() -> Self {
        Self {
            deleted: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl opencoder_store::Store for StubStore {
    fn backend_name(&self) -> &'static str {
        "stub"
    }
    async fn create_session(&self, _: &SessionMeta) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn get_session(&self, _: &str) -> anyhow::Result<Option<SessionMeta>> {
        unimplemented!()
    }
    async fn list_sessions(&self, _: &SessionFilter) -> anyhow::Result<Vec<SessionListItem>> {
        unimplemented!()
    }
    async fn update_session(&self, _: &str, _: &SessionPatch) -> anyhow::Result<()> {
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
    async fn load_messages(&self, _: &str) -> anyhow::Result<Vec<Message>> {
        unimplemented!()
    }
    async fn last_message_seq(&self, _: &str) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn admit_input(&self, _: &SessionInput) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn pending_inputs(&self, _: &str, _: Delivery) -> anyhow::Result<Vec<SessionInput>> {
        unimplemented!()
    }
    async fn promote_inputs(&self, _: &str, _: i64, _: Delivery) -> anyhow::Result<Vec<i64>> {
        unimplemented!()
    }
    async fn promote_next_queued(&self, _: &str) -> anyhow::Result<Option<i64>> {
        unimplemented!()
    }
    async fn claim_next_queue(&self, _: &str) -> anyhow::Result<Option<(i64, SessionInput)>> {
        unimplemented!()
    }
    async fn delete_input(&self, id: i64) -> anyhow::Result<()> {
        self.deleted.lock().unwrap().push(id);
        Ok(())
    }
    async fn swap_input_order(&self, _: &str, _: i64, _: i64) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn append_events(&self, _: &[SessionEventRecord]) -> anyhow::Result<Vec<i64>> {
        unimplemented!()
    }
    async fn events_after(&self, _: &str, _: i64) -> anyhow::Result<Vec<SessionEventRecord>> {
        unimplemented!()
    }
    async fn last_event_seq(&self, _: &str) -> anyhow::Result<i64> {
        unimplemented!()
    }
    async fn create_subagent_task(&self, _: &SubagentTaskRecord) -> anyhow::Result<()> {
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
    async fn list_subagent_tasks(&self, _: &str) -> anyhow::Result<Vec<SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn get_subagent_task(&self, _: &str) -> anyhow::Result<Option<SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn cancel_subagent_task(&self, _: &str, _: &str) -> anyhow::Result<()> {
        unimplemented!()
    }
}

pub fn empty_hits(body: Rect) -> MouseHits {
    MouseHits {
        jump_btn: None,
        top_btn: None,
        queue_toggle_btn: None,
        body: Some(body),
        queue_panel: None,
        queue_total: 0,
        queue_btns: Vec::new(),
        attach_del_btns: Vec::new(),
        thinking_btns: Vec::new(),
        subagent_btns: Vec::new(),
        subagent_group_btns: Vec::new(),
        tool_call_btns: Vec::new(),
        compaction_btns: Vec::new(),
        live_btns: Vec::new(),
        subagent_cancel_btns: Vec::new(),
        keymap_btns: Vec::new(),
        total_rows: 0,
    }
}

/// Parent whose own content is short but wraps a long, unfinalized subagent
/// child. The child view owns rows that do not exist in the parent, so
/// selecting those rows proves which view the interaction reads from.
pub fn parent_with_long_subagent() -> ChatView {
    let mut chat = ChatView::default();
    chat.apply(&SessionEvent::TextDelta("parent preamble".into()));
    chat.apply(&SessionEvent::Done);
    chat.apply(&SessionEvent::SubagentStart {
        id: "s1".into(),
        kind: "explore".into(),
        prompt: "find it".into(),
        child_session_id: "c1".into(),
    });
    let child_text = (0..40)
        .map(|i| format!("child output line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    chat.apply(&SessionEvent::SubagentChild {
        id: "s1".into(),
        ev: Box::new(SessionEvent::TextDelta(child_text)),
    });
    // Seal the child view's Say: an OPEN Say streams only in the TURN LIVE
    // REGION (flatten skips it), while this fixture needs the child's rows
    // as TRANSCRIPT content for the scroll-clamp math below.
    chat.apply(&SessionEvent::SubagentChild {
        id: "s1".into(),
        ev: Box::new(SessionEvent::Done),
    });
    chat
}
