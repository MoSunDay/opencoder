//! Counting spy for the `/task` switch read-count tests.
//!
//! Delegates EVERY `Store` method a switch can reach to a real in-memory
//! `TursoStore` — including the methods whose trait default is a lossy stub
//! (`harness_runtime`, the session model-override rows), so the switch under
//! test runs against a real store — and records `(method, session id)` for
//! the session-row reads the switch is supposed to make exactly once per
//! target. Only the two DAG run-status moves keep their trait default: their
//! signatures name a crate the TUI does not depend on, and no switch calls them.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::brain::layered::{
    LayeredChange, LayeredEvent, LayeredOperation, LayeredSnapshot,
};
use opencoder_core::fleet::MessageCursor;
use opencoder_core::harness::HarnessRuntime;
use opencoder_core::identity::Role as IdentityRole;
use opencoder_core::MessageUsage;
use opencoder_store::inventory::InventorySources;
use opencoder_store::reporting::{PendingReport, ReportAck, ReportRunState};
use opencoder_store::store::dag_snapshot::DagStepSnapshot;
use opencoder_store::{
    BrainCapabilityDetail, BrainCapabilityRecord, BrainEngInputRecord, BrainVectorHit,
    BrainVectorWrite, ClearNodeDialogs, ConvergedDagRun, DagDefRecord, DagEventRecord,
    DagRunRecord, Delivery, GuardedDelete, ImportReport, InputAdmission, MessageChunkPage,
    MessageRow, NodeRecord, NodeTaskRecord, NodeTaskStatus, PayloadChunkRecord, PlatformUser,
    ScheduleDefRecord, ScheduleRunRecord, SessionEventPage, SessionEventRecord, SessionFilter,
    SessionInput, SessionListItem, SessionMeta, SessionModelOverrides, SessionPatch, Store,
    SubagentTaskRecord, TeamTopicRunRecord, TodoEventPage, TodoEventRecord, TodoItemRecord,
    TodoWorkflowDetail, TodoWorkflowRecord, TodoWorkflowSummary, TursoStore,
};

/// Observed `(method, session id)` reads in call order.
pub(super) type ReadLog = Vec<(&'static str, String)>;

pub(super) struct CountingStore {
    inner: Arc<TursoStore>,
    reads: Mutex<ReadLog>,
}

impl CountingStore {
    /// Opens an in-memory store behind the spy. Returns both handles: seeding
    /// goes through the raw store (unrecorded), the switch through the spy.
    pub(super) async fn open() -> (Arc<Self>, Arc<dyn Store>) {
        let inner = Arc::new(TursoStore::open_memory().await.unwrap());
        let spy = Arc::new(CountingStore {
            inner,
            reads: Mutex::new(Vec::new()),
        });
        let store: Arc<dyn Store> = spy.clone();
        (spy, store)
    }

    /// The unrecorded store behind the spy: fixtures seed through it.
    pub(super) fn raw(&self) -> &Arc<TursoStore> {
        &self.inner
    }

    /// How often `method` was called for the session `id`.
    pub(super) fn count(&self, method: &str, id: &str) -> usize {
        self.log()
            .iter()
            .filter(|(m, i)| *m == method && i == id)
            .count()
    }

    /// Every recorded read so far, in call order (for assertion messages).
    pub(super) fn log(&self) -> ReadLog {
        self.reads.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn record(&self, method: &'static str, id: &str) {
        self.reads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((method, id.to_string()));
    }
}

/// Emit the complete `Store` impl, one forwarding method per entry.
///
/// `#[async_trait]` rewrites only the plain `async fn` items it can see, so
/// the entries are folded into method tokens FIRST and the annotated impl is
/// emitted LAST: an impl emitted with the entries still as nested macro
/// invocations would be annotated before they expand. Entries are folded two
/// per step to stay inside the default `recursion_limit`.
///
/// Entry syntax: `{ <id>: name(..) -> ret }` records `(name, id)` before
/// delegating; `{ none: name(..) -> ret }` only delegates.
macro_rules! forward_store {
    (@log $me:expr, none, $name:ident) => {};
    (@log $me:expr, $id:ident, $name:ident) => {
        $me.record(stringify!($name), $id)
    };
    (@acc { $($out:tt)* }
        { $id:ident: $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty }
        { $id2:ident: $name2:ident($($arg2:ident: $ty2:ty),*) -> $ret2:ty }
        $($rest:tt)*) => {
        forward_store! {
            @acc {
                $($out)*
                async fn $name(&self, $($arg: $ty),*) -> $ret {
                    forward_store!(@log self, $id, $name);
                    self.inner.$name($($arg),*).await
                }
                async fn $name2(&self, $($arg2: $ty2),*) -> $ret2 {
                    forward_store!(@log self, $id2, $name2);
                    self.inner.$name2($($arg2),*).await
                }
            }
            $($rest)*
        }
    };
    (@acc { $($out:tt)* } { $id:ident: $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty }) => {
        forward_store! {
            @acc {
                $($out)*
                async fn $name(&self, $($arg: $ty),*) -> $ret {
                    forward_store!(@log self, $id, $name);
                    self.inner.$name($($arg),*).await
                }
            }
        }
    };
    (@acc { $($out:tt)* }) => {
        #[async_trait]
        impl Store for CountingStore {
            fn backend_name(&self) -> &'static str {
                self.inner.backend_name()
            }
            $($out)*
        }
    };
    ($($entry:tt)*) => {
        forward_store! { @acc {} $($entry)* }
    };
}

forward_store! {
    { none: reporting_recover() -> Result<()> }
    { none: reporting_format(reader: u32, writer: u32) -> Result<()> }
    { none: pending_reports(after: Option<&str>, limit: u32) -> Result<Vec<PendingReport>> }
    { none: has_pending_reports() -> Result<bool> }
    { none: report_ack(ack: &ReportAck) -> Result<()> }
    { none: report_acks() -> Result<Vec<ReportAck>> }
    { none: report_run_state(id: &str) -> Result<Option<ReportRunState>> }
    { none: report_operation(id: &str, operation: &str) -> Result<Option<LayeredOperation>> }
    { none: inventory_sources(after: Option<u64>) -> Result<InventorySources> }
    { none: brain_layered(id: &str) -> Result<Option<LayeredSnapshot>> }
    { none: commit_brain_layered(change: &LayeredChange) -> Result<LayeredSnapshot> }
    { none: brain_layered_events(id: &str, after: u64, limit: u32) -> Result<Vec<LayeredEvent>> }
    { none: set_message_usage(session_id: &str, message_id: &str, usage: &MessageUsage) -> Result<()> }
    { id: harness_runtime(id: &str) -> Result<Option<HarnessRuntime>> }
    { none: set_harness_runtime(id: &str, runtime: &HarnessRuntime) -> Result<()> }
    { none: create_session(meta: &SessionMeta) -> Result<()> }
    { none: create_session_with_model_overrides(meta: &SessionMeta,
        overrides: Option<&SessionModelOverrides>) -> Result<()> }
    { none: get_session_model_overrides(id: &str) -> Result<Option<SessionModelOverrides>> }
    { none: set_session_model_overrides(id: &str,
        overrides: Option<&SessionModelOverrides>) -> Result<()> }
    { id: get_session(id: &str) -> Result<Option<SessionMeta>> }
    { none: list_sessions(filter: &SessionFilter) -> Result<Vec<SessionListItem>> }
    { none: list_execution_sessions(filter: &SessionFilter) -> Result<Vec<SessionListItem>> }
    { none: update_session(id: &str, patch: &SessionPatch) -> Result<()> }
    { none: delete_session(id: &str) -> Result<()> }
    { none: clear_other_sessions(keep_session_id: &str) -> Result<u64> }
    { none: append_message(session_id: &str, msg: &opencoder_core::Message) -> Result<i64> }
    { none: append_messages(session_id: &str, msgs: &[opencoder_core::Message]) -> Result<Vec<i64>> }
    { none: load_messages(session_id: &str) -> Result<Vec<opencoder_core::Message>> }
    { none: load_messages_after(session_id: &str,
        skip_count: i64) -> Result<Vec<opencoder_core::Message>> }
    { none: last_message_seq(session_id: &str) -> Result<i64> }
    { none: load_message_rows(session_id: &str) -> Result<Vec<MessageRow>> }
    { none: load_message_page(session_id: &str, cursor: MessageCursor, chunk_bytes: usize,
        raw_budget: usize) -> Result<MessageChunkPage> }
    { none: load_transcript_page(session_id: &str, cursor: MessageCursor, chunk_bytes: usize,
        raw_budget: usize) -> Result<MessageChunkPage> }
    { none: admit_input(input: &SessionInput) -> Result<i64> }
    { none: admit_input_once(input: &SessionInput) -> Result<InputAdmission> }
    { none: pending_inputs(session_id: &str, delivery: Delivery) -> Result<Vec<SessionInput>> }
    { none: promote_inputs(session_id: &str, up_to_admitted_seq: i64,
        delivery: Delivery) -> Result<Vec<i64>> }
    { none: promote_next_queued(session_id: &str) -> Result<Option<i64>> }
    { none: claim_next_queue(session_id: &str) -> Result<Option<(i64, SessionInput)>> }
    { none: unpromote_inputs(session_id: &str, seqs: &[i64]) -> Result<()> }
    { none: mark_inputs_recorded(session_id: &str, seqs: &[i64]) -> Result<()> }
    { none: recover_orphan_inputs(session_id: &str) -> Result<u64> }
    { none: orphan_inputs(session_id: &str) -> Result<Vec<SessionInput>> }
    { none: delete_input(input_id: i64) -> Result<()> }
    { none: swap_input_order(session_id: &str, seq_a: i64, seq_b: i64) -> Result<()> }
    { none: append_events(events: &[SessionEventRecord]) -> Result<Vec<i64>> }
    { none: events_after(session_id: &str, after_seq: i64) -> Result<Vec<SessionEventRecord>> }
    { none: events_page(session_id: &str, after_seq: i64, limit: u32,
        payload_budget: usize) -> Result<SessionEventPage> }
    { none: events_tail(session_id: &str, after_seq: i64, max_rows: u32,
        payload_budget: usize) -> Result<SessionEventPage> }
    { none: event_payload_chunk(session_id: &str, seq: i64, offset: u64,
        max_bytes: usize) -> Result<Option<PayloadChunkRecord>> }
    { none: last_event_seq(session_id: &str) -> Result<i64> }
    { none: dag_step_snapshot(id: &str) -> Result<DagStepSnapshot> }
    { none: create_subagent_task(record: &SubagentTaskRecord) -> Result<()> }
    { none: complete_subagent_task(parent_session_id: &str, task_id: &str, result: &str,
        ok: bool) -> Result<()> }
    { parent_session_id: list_subagent_tasks(
        parent_session_id: &str) -> Result<Vec<SubagentTaskRecord>> }
    { none: list_subagent_task_meta(parent_session_id: &str) -> Result<Vec<SubagentTaskRecord>> }
    { none: get_subagent_task_in_parent(parent_session_id: &str,
        task_id: &str) -> Result<Option<SubagentTaskRecord>> }
    { none: get_subagent_task(task_id: &str) -> Result<Option<SubagentTaskRecord>> }
    { none: cancel_subagent_task(parent_session_id: &str, task_id: &str) -> Result<()> }
    { none: create_todo_workflow(workflow: &TodoWorkflowRecord, items: &[TodoItemRecord],
        event: &TodoEventRecord) -> Result<i64> }
    { none: get_todo_workflow(id: &str) -> Result<Option<TodoWorkflowRecord>> }
    { none: get_todo_workflow_detail(id: &str) -> Result<Option<TodoWorkflowDetail>> }
    { none: list_todo_workflows(limit: u32) -> Result<Vec<TodoWorkflowSummary>> }
    { none: list_todo_items(workflow_id: &str) -> Result<Vec<TodoItemRecord>> }
    { none: list_todo_items_page(workflow_id: &str, after_ordinal: Option<i64>,
        limit: u32) -> Result<opencoder_store::TodoItemPage> }
    { none: todo_workflow_field_chunk(workflow_id: &str, field: &str, offset: u64,
        max_bytes: usize) -> Result<Option<PayloadChunkRecord>> }
    { none: todo_item_field_chunk(workflow_id: &str, todo_id: &str, field: &str, offset: u64,
        max_bytes: usize) -> Result<Option<PayloadChunkRecord>> }
    { none: commit_todo_transition(workflow: &TodoWorkflowRecord, items: &[TodoItemRecord],
        event: &TodoEventRecord) -> Result<i64> }
    { none: todo_events_after(workflow_id: &str, after_seq: i64) -> Result<Vec<TodoEventRecord>> }
    { none: todo_events_page(workflow_id: &str, after_seq: i64, limit: u32,
        payload_budget: usize) -> Result<TodoEventPage> }
    { none: todo_events_before(workflow_id: &str, before_seq: i64, limit: u32,
        payload_budget: usize) -> Result<TodoEventPage> }
    { none: last_todo_event_seq(workflow_id: &str) -> Result<i64> }
    { none: todo_event_payload_chunk(workflow_id: &str, seq: i64, offset: u64,
        max_bytes: usize) -> Result<Option<PayloadChunkRecord>> }
    { none: create_brain_capability(capability: &BrainCapabilityRecord,
        eng_inputs: &[BrainEngInputRecord]) -> Result<()> }
    { none: update_brain_capability(capability: &BrainCapabilityRecord,
        eng_inputs: &[BrainEngInputRecord]) -> Result<()> }
    { none: delete_brain_capability(id: &str) -> Result<()> }
    { none: get_brain_capability(id: &str) -> Result<Option<BrainCapabilityDetail>> }
    { none: list_brain_capabilities() -> Result<Vec<BrainCapabilityDetail>> }
    { none: upsert_brain_vector(capability_id: &str, dim: i64, model: &str, emb: &[u8],
        updated_at: i64) -> Result<()> }
    { none: create_brain_capability_with_vector(capability: &BrainCapabilityRecord,
        eng_inputs: &[BrainEngInputRecord], vector: &BrainVectorWrite) -> Result<()> }
    { none: update_brain_capability_with_vector(capability: &BrainCapabilityRecord,
        eng_inputs: &[BrainEngInputRecord], vector: &BrainVectorWrite) -> Result<()> }
    { none: update_brain_capability_if_version(capability: &BrainCapabilityRecord,
        eng_inputs: &[BrainEngInputRecord], vector: &BrainVectorWrite,
        expected: Option<&str>) -> Result<()> }
    { none: search_brain_vectors(model: &str, query_emb: &[u8],
        limit: u32) -> Result<Vec<BrainVectorHit>> }
    { none: find_user_by_token_hash(token_hash: &str) -> Result<Option<PlatformUser>> }
    { none: find_user_by_name(name: &str) -> Result<Option<PlatformUser>> }
    { none: list_users() -> Result<Vec<PlatformUser>> }
    { none: create_user(name: &str, token_hash: &str, role: IdentityRole,
        created_at: i64) -> Result<PlatformUser> }
    { none: delete_user(name: &str) -> Result<bool> }
    { none: delete_user_guarding_last_admin(name: &str) -> Result<GuardedDelete> }
    { none: update_user_token_hash(name: &str, token_hash: &str) -> Result<bool> }
    { none: update_user_role(name: &str, role: IdentityRole) -> Result<bool> }
    { none: list_access_tokens() -> Result<Vec<opencoder_store::AccessToken>> }
    { none: create_access_token(token: &opencoder_store::AccessToken, hash: &str) -> Result<()> }
    { none: revoke_access_token(id: &str, now: i64) -> Result<bool> }
    { none: count_admin_users() -> Result<i64> }
    { none: register_node(name: &str, version: Option<&str>, workdir: Option<&str>, addr: Option<&str>,
        now_ms: i64) -> Result<NodeRecord> }
    { none: list_nodes() -> Result<Vec<NodeRecord>> }
    { none: get_node(id: &str) -> Result<Option<NodeRecord>> }
    { none: delete_node(id: &str) -> Result<()> }
    { none: heartbeat_node(id: &str, now_ms: i64) -> Result<Vec<String>> }
    { none: dispatch_node_task(task_id: &str, session_id: &str, node_id: &str, title: Option<&str>,
        prompt: &str, agent: Option<&str>, model: Option<&str>,
        now_ms: i64) -> Result<NodeTaskRecord> }
    { none: dispatch_node_task_for_session(task_id: &str, session_id: &str, node_id: &str,
        title: Option<&str>, prompt: &str, agent: Option<&str>, model: Option<&str>,
        now_ms: i64) -> Result<NodeTaskRecord> }
    { none: claim_next_node_task(node_id: &str, now_ms: i64) -> Result<Option<NodeTaskRecord>> }
    { none: update_node_task_status(task_id: &str, status: NodeTaskStatus, error: Option<&str>,
        now_ms: i64) -> Result<()> }
    { none: request_node_task_cancel(task_id: &str) -> Result<Option<NodeTaskStatus>> }
    { none: list_node_tasks(node_id: &str, limit: u32) -> Result<Vec<NodeTaskRecord>> }
    { none: get_node_task(task_id: &str) -> Result<Option<NodeTaskRecord>> }
    { none: list_node_tasks_filtered(node_id: Option<&str>, status: Option<NodeTaskStatus>,
        limit: u32) -> Result<Vec<NodeTaskRecord>> }
    { none: get_node_task_by_session(session_id: &str) -> Result<Option<NodeTaskRecord>> }
    { none: converge_lost_node_tasks(now_ms: i64, stale_ms: i64) -> Result<Vec<NodeTaskRecord>> }
    { none: clear_node_dialogs(node_id: &str) -> Result<ClearNodeDialogs> }
    { none: delete_sessions(ids: &[String]) -> Result<u64> }
    { none: upsert_dag_def(def: &DagDefRecord) -> Result<()> }
    { none: list_dag_defs() -> Result<Vec<DagDefRecord>> }
    { none: get_dag_def(id: &str) -> Result<Option<DagDefRecord>> }
    { none: delete_dag_def(id: &str) -> Result<()> }
    { none: dispatch_dag_run(run: &DagRunRecord) -> Result<DagRunRecord> }
    { none: claim_next_dag_run(node_id: &str, now_ms: i64) -> Result<Option<DagRunRecord>> }
    { none: cancel_dag_run(run_id: &str, now_ms: i64) -> Result<()> }
    { none: cancelling_dag_runs(node_id: &str) -> Result<Vec<String>> }
    { none: get_dag_run(id: &str) -> Result<Option<DagRunRecord>> }
    { none: list_dag_runs(limit: u32) -> Result<Vec<DagRunRecord>> }
    { none: append_dag_events(events: &[DagEventRecord]) -> Result<Vec<i64>> }
    { none: dag_events_after(run_id: &str, after: i64, limit: u32) -> Result<Vec<DagEventRecord>> }
    { none: converge_lost_dag_runs(now_ms: i64, stale_ms: i64) -> Result<Vec<ConvergedDagRun>> }
    { none: upsert_team_topic_run(rec: &TeamTopicRunRecord) -> Result<()> }
    { none: finish_team_topic_run(topic_id: &str) -> Result<()> }
    { none: list_team_topic_runs(topic_id: &str) -> Result<Vec<TeamTopicRunRecord>> }
    { none: record_schedule_run(rec: &ScheduleRunRecord) -> Result<()> }
    { none: last_schedule_run(schedule_id: &str) -> Result<Option<ScheduleRunRecord>> }
    { none: list_schedule_runs(schedule_id: &str, limit: u32) -> Result<Vec<ScheduleRunRecord>> }
    { none: upsert_schedule(job: &opencoder_core::config::ScheduleJob, now_ms: i64) -> Result<()> }
    { none: get_schedule(id: &str) -> Result<Option<ScheduleDefRecord>> }
    { none: list_schedules() -> Result<Vec<ScheduleDefRecord>> }
    { none: delete_schedule(id: &str) -> Result<()> }
    { none: import_messages(session_id: &str, msgs: &[opencoder_core::Message]) -> Result<ImportReport> }
}
