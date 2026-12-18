use opencoder_core::Message;
use serde::{Deserialize, Serialize};

/// Normal top-level session.
pub const TASK_TYPE_PARENT: &str = "parent";
/// Child session spawned by a `task` subagent invocation.
pub const TASK_TYPE_SUBAGENT: &str = "subagent";
/// Session created for an Agent step inside a DAG. It is an execution detail,
/// not a top-level chat conversation.
pub const TASK_TYPE_AGENT_STEP: &str = "agent_step";
/// Internal parent session used by the todos workflow scheduler.
pub const TASK_TYPE_TODO_WORKFLOW: &str = "todo_workflow";
/// Full primary session assigned to one focused TODO.
pub const TASK_TYPE_TODO: &str = "todo";
/// Primary session assigned to a project-module todo run.
pub const TASK_TYPE_PROJECT: &str = "project";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    /// Lane tag for execution-owned sessions (`"operator"`, `"agent"`,
    /// `"dag"`, `"team"`, ...). `None` for interactive/TUI sessions and rows
    /// created before tagging existed. Store-level list filters use it to
    /// keep operator sessions out of the default lanes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir_hash: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_seq: Option<i64>,
    /// Image URLs preserved across compaction (most recent <=4), persisted
    /// to `summary_images_json` so resume can rebuild the synthetic summary
    /// message WITHOUT reloading the soft-deleted compacted head.
    #[serde(default)]
    pub summary_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// Lifecycle role of this session: `"parent"` for normal top-level
    /// sessions, `"subagent"` for child sessions spawned by a `task` subagent.
    /// `None` (in-memory default) is treated as `"parent"`. Stored as a
    /// NOT NULL column in the DB so it can be indexed and filtered cheaply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
    /// User-edited task description text, persisted via the /requirement
    /// slash command so it survives session resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_images: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_plan: Option<String>,
    /// When true, clears all compaction metadata: `summary`, `summary_seq`,
    /// and `summary_images_json` are set to NULL. Used by the handoff path to
    /// remove stale compaction state -- handoff and compaction are mutually
    /// exclusive, and handoff supersedes any prior compaction. Without this,
    /// a residual `summary_seq` would be picked over the newer `handoff_seq`
    /// in `prev_skip = summary_seq.or(handoff_seq)`, producing an OFFSET that
    /// is too small and re-loading already-summarized messages.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_summary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_handoff: bool,
    /// When true, sets `skill` to NULL (clears the active skill). Used
    /// separately from `skill: None` (which means "don't touch").
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_skill: bool,
    /// When true, sets `agent` to NULL (clears the persisted agent). Used
    /// separately from `agent: None` (which means "don't touch"): the web
    /// layer's TOCTOU rollback needs it to restore a NULL agent — a plain
    /// `agent: None` patch would be a silent no-op.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_agent: bool,
    /// When true, sets `model` to NULL (clears the persisted model). Same
    /// purpose as `clear_agent` for the model column.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_model: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement: Option<String>,
    /// When true, sets `requirement` to NULL (clears the user annotation).
    /// Used separately from `requirement: None` (which means "don't touch") so
    /// an explicit empty annotation save can be distinguished from no-op.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_requirement: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

impl SessionPatch {
    /// Build the rollback patch for the `agent` column from the pre-switch
    /// row captured by the caller.
    ///
    /// Restores the captured value when present. When the column was NULL —
    /// or the capture read failed (`old` is `None`; a drain running implies
    /// the row exists) — the column is CLEARED: `agent: None` alone means
    /// "don't touch", so it would be a silent no-op and leave the refused
    /// switch persisted. Always bumps `updated_at`.
    pub fn rollback_agent(old: Option<&SessionMeta>) -> SessionPatch {
        let v = old.and_then(|m| m.agent.clone());
        SessionPatch {
            agent: v.clone(),
            clear_agent: v.is_none(),
            updated_at: Some(opencoder_core::message::now_ms()),
            ..Default::default()
        }
    }

    /// Build the rollback patch for the `model` column from the pre-switch
    /// row. See [`SessionPatch::rollback_agent`] for the NULL / failed-read
    /// clearing semantics.
    pub fn rollback_model(old: Option<&SessionMeta>) -> SessionPatch {
        let v = old.and_then(|m| m.model.clone());
        SessionPatch {
            model: v.clone(),
            clear_model: v.is_none(),
            updated_at: Some(opencoder_core::message::now_ms()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionFilter {
    pub limit: u32,
    pub cursor: Option<String>,
    pub workdir_hash: Option<String>,
    pub search: Option<String>,
    pub include_subagents: bool,
    /// Exact-match lane filter. When unset, rows tagged `operator` are
    /// excluded from every list lane (they are execution detail, never
    /// chat history); pass `Some("operator")` to inspect them.
    pub kind: Option<String>,
}

impl Default for SessionFilter {
    fn default() -> Self {
        SessionFilter {
            limit: 50,
            cursor: None,
            workdir_hash: None,
            search: None,
            include_subagents: false,
            kind: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionListItem {
    pub id: String,
    /// Lane tag written at session creation (`SessionMeta.kind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
    /// The session's active skill **body** (full instruction text), when one
    /// is set. The store persists the body, not the name; display layers
    /// derive a name by matching it against `discover_skills()`.
    #[serde(default)]
    pub skill: Option<String>,
    pub model: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub preview: String,
    /// True once at least one `role = 'user'` message is persisted for the
    /// session. Exact on the single-statement listing path; the point-lookup
    /// fallback (unreadable storage) answers from the covering message index
    /// alone, i.e. "any message is persisted" -- an upper bound that still
    /// hides an empty session.
    #[serde(default)]
    pub has_user_message: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    #[default]
    Steer,
    Queue,
}

impl Delivery {
    pub fn as_str(&self) -> &'static str {
        match self {
            Delivery::Steer => "steer",
            Delivery::Queue => "queue",
        }
    }
    /// Parse a delivery name, tolerating case and surrounding whitespace
    /// (`" queue "` is `Queue`). Returns `None` for unrecognized values.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "steer" => Some(Delivery::Steer),
            "queue" => Some(Delivery::Queue),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    pub id: String,
    pub session_id: String,
    pub delivery: Delivery,
    pub prompt: String,
    /// Image attachments carried alongside the prompt as data URIs
    /// (`data:image/<fmt>;base64,...`). Empty for plain-text inputs. Persisted
    /// in `session_inputs.images_json` so steered/queued/resumed inputs keep
    /// their images across turn boundaries and restarts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// Display-only text for the TUI queue/steer panel, preserved verbatim
    /// (may contain the `$skill` token). NULL for rows admitted without a
    /// distinct display form — consumers fall back to `prompt`. Never fed to
    /// the LLM (drain always reads `prompt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
    pub admitted_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_seq: Option<i64>,
}

/// Result of admitting an input under a caller-supplied idempotency key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputAdmission {
    /// Stable database row sequence. Retries return the original value.
    pub seq: i64,
    /// True only for the call that created the durable row.
    pub inserted: bool,
}

/// A reused input id whose semantic prompt payload differs from the original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputConflict {
    pub session_id: String,
    pub input_id: String,
}

impl std::fmt::Display for InputConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "input id {:?} already exists for session {:?} with a different payload",
            self.input_id, self.session_id
        )
    }
}

impl std::error::Error for InputConflict {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    PromptAdmitted,
    PromptPromoted,
    TextDelta,
    ToolStart,
    ToolEnd,
    AgentSwitched,
    ModelSwitched,
    Compaction,
    Step,
    Interrupted,
    Done,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEventRecord {
    pub session_id: String,
    pub kind: EventKind,
    pub payload: serde_json::Value,
    pub ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    /// Granular SSE event-name string preserved for lossless replay.
    /// Older records (pre-migration) lack this; callers fall back to
    /// `event_kind_str(kind)` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sse_kind: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub sessions: u32,
    pub messages: u32,
    pub skipped: u32,
}

/// Lifecycle status of a subagent task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
    /// Interrupted mid-run. The parent `task` tool_use is left open (no
    /// tool_result) so the child can be replayed on the next user turn. Distinct
    /// from `Failed` (a natural error result) and `Completed` (a real result).
    Cancelled,
    /// Forward-compat fallback produced only by `#[serde(other)]` when an
    /// unknown status string is deserialized from JSON. The DB TEXT path uses
    /// `as_str()`/`parse()`; `"unknown"` round-trips to `Unknown`, while any
    /// other unrecognized string still falls back to `Running` (still-in-flight).
    #[serde(other)]
    Unknown,
}

impl SubagentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubagentStatus::Running => "running",
            SubagentStatus::Completed => "completed",
            SubagentStatus::Failed => "failed",
            SubagentStatus::Cancelled => "cancelled",
            SubagentStatus::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "running" => SubagentStatus::Running,
            "completed" => SubagentStatus::Completed,
            "failed" => SubagentStatus::Failed,
            "cancelled" => SubagentStatus::Cancelled,
            "unknown" => SubagentStatus::Unknown,
            _ => SubagentStatus::Running,
        }
    }
}

/// A parent-child agent relationship record stored in `subagent_tasks`.
/// Captures the prompt submitted, the final result, and lifecycle metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentTaskRecord {
    pub task_id: String,
    pub parent_session_id: String,
    pub child_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_message_id: Option<String>,
    pub agent: String,
    pub prompt: String,
    /// Human/agent-readable alias generated at launch ("<adjective>-<noun>",
    /// deduped within the parent session). Nullable: rows written before the
    /// v43 migration carry NULL. A display alias only -- identity is
    /// `task_id`; it is deliberately NOT part of the unique key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    pub status: SubagentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
}

/// Lifecycle state of a session-scoped background shell (`bg_shells`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgShellStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl BgShellStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            BgShellStatus::Running => "running",
            BgShellStatus::Completed => "completed",
            BgShellStatus::Failed => "failed",
            BgShellStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "running" => BgShellStatus::Running,
            "completed" => BgShellStatus::Completed,
            "failed" => BgShellStatus::Failed,
            "cancelled" => BgShellStatus::Cancelled,
            _ => BgShellStatus::Running,
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, BgShellStatus::Running)
    }
}

/// Persisted lifecycle record for a session-scoped background shell
/// (`bash`/`powershell` invoked with `background: true`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BgShellRecord {
    pub bg_id: String,
    pub session_id: String,
    pub command: String,
    pub workdir: String,
    pub pid: u32,
    pub status: BgShellStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub output_path: String,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Synthetic session created to execute one dispatched node task
/// (`node_tasks.session_id`; mirrors `TASK_TYPE_PARENT` / `TASK_TYPE_TODO`).
pub const TASK_TYPE_NODE: &str = "node";

/// A registered worker node in the multi-node fleet (`nodes` table row).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRecord {
    /// Server-issued ULID. Stable across re-registrations of the same
    /// `name`, so already-dispatched node tasks never dangle.
    pub id: String,
    /// User-friendly unique name (the upsert key for re-registration).
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// First registration time (epoch ms, server clock). Never rewritten.
    #[serde(default)]
    pub first_seen: i64,
    /// Last heartbeat time (epoch ms, server receive clock).
    #[serde(default)]
    pub last_seen_at: i64,
    /// Derived liveness: `online` | `idle` | `busy` | `lost`.
    #[serde(default)]
    pub last_status: String,
    /// Most recently claimed node task (kept after completion so UIs can show
    /// the latest work); see `node_tasks.id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_task_id: Option<String>,
    /// Last observed address: the client-declared value, else the TCP source
    /// IP captured at registration. None only for pre-migration rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_addr: Option<String>,
}

/// Lifecycle status of a dispatched node task.
///
/// State machine: `pending -> running -> done | error | cancelled`;
/// `pending/running -> cancelling -> cancelled | error | done` is also a legal
/// collapse. Terminal states (`done`/`error`/`cancelled`) never transition again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeTaskStatus {
    Pending,
    Running,
    Done,
    Error,
    Cancelled,
    /// A cancel was requested while the task was pending or running; the node
    /// picks it up on its next heartbeat and collapses to a terminal state.
    Cancelling,
}

impl NodeTaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeTaskStatus::Pending => "pending",
            NodeTaskStatus::Running => "running",
            NodeTaskStatus::Done => "done",
            NodeTaskStatus::Error => "error",
            NodeTaskStatus::Cancelled => "cancelled",
            NodeTaskStatus::Cancelling => "cancelling",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "running" => NodeTaskStatus::Running,
            "done" => NodeTaskStatus::Done,
            "error" => NodeTaskStatus::Error,
            "cancelled" => NodeTaskStatus::Cancelled,
            "cancelling" => NodeTaskStatus::Cancelling,
            _ => NodeTaskStatus::Pending,
        }
    }

    /// Terminal states accept no further transitions.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            NodeTaskStatus::Done | NodeTaskStatus::Error | NodeTaskStatus::Cancelled
        )
    }
}

/// One queued/executed task on a worker node (`node_tasks` table row).
/// Each task owns exactly one synthetic session (`task_type == "node"`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeTaskRecord {
    pub id: String,
    pub node_id: String,
    /// Synthetic session id driving the execution; unique per task.
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: NodeTaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Cancel flag set by `request_node_task_cancel`; read by the node's
    /// heartbeat alongside `status == cancelling`.
    #[serde(default)]
    pub cancel_requested: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

/// Result of a node-dialog bulk clear ([`crate::Store::clear_node_dialogs`]):
/// `removed` counts deleted session rows; `skipped` lists the session ids
/// kept because their node task was still pending/running/cancelling.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClearNodeDialogs {
    pub removed: u64,
    pub skipped: Vec<String>,
}

pub fn message_preview(msgs: &[Message], max_chars: usize) -> String {
    let mut out = String::new();
    for m in msgs {
        if m.role != opencoder_core::Role::User {
            continue;
        }
        let t = m.text();
        if t.is_empty() {
            continue;
        }
        out = t.chars().take(max_chars).collect();
        break;
    }
    out
}

/// Raw persisted message row — the read model of the P3 node message relay.
///
/// Unlike [`Message`] this keeps the per-session `seq` (the resume/compaction
/// boundary unit) and the blocks as an already-parsed raw JSON value, so a
/// relay can forward exactly what the worker stored without re-interpreting
/// block kinds. Produced by `Store::load_message_rows`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRow {
    /// Persisted per-session sequence number (`messages.seq`).
    pub seq: i64,
    /// Stored role literal: `system | user | assistant | tool`.
    pub role: String,
    /// Raw stored `blocks_json`, parsed as a JSON value (array of blocks).
    pub blocks: serde_json::Value,
    /// Emitter clock (epoch ms) persisted with the row.
    pub created_at: i64,
}

/// Bounded raw slice of one persisted `blocks_json` value. The slice is taken
/// in SQL before Turso materializes it, so legacy oversized rows stay bounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageChunkRecord {
    pub seq: i64,
    pub role: String,
    pub created_at: i64,
    pub offset: u64,
    pub total_bytes: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageChunkPage {
    pub chunks: Vec<MessageChunkRecord>,
    pub next_cursor: Option<opencoder_core::fleet::MessageCursor>,
}

#[derive(Debug, Clone)]
pub struct SessionEventPage {
    pub events: Vec<SessionEventRecord>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadChunkRecord {
    pub total_bytes: u64,
    pub bytes: Vec<u8>,
}

/// Persisted DAG definition (`dag_defs`): the spec under its stable id.
/// `spec.name` is unique — upsert replaces the row with the same name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DagDefRecord {
    pub id: String,
    pub name: String,
    /// Raw spec JSON (`spec_json`) — parsed lazily by readers.
    pub spec_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One dispatched workflow run (`dag_runs`). The `spec_json` SNAPSHOT is
/// copied at dispatch time so later def edits never mutate an in-flight
/// run. `node_id` is `None` while queued for "any node" and set at claim.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DagRunRecord {
    pub id: String,
    pub dag_id: String,
    /// Display name captured from the spec snapshot at dispatch.
    pub name: String,
    pub spec_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub status: opencoder_dag::DagRunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

/// One node-uploaded DAG event (`dag_events`, append-only). The browser UI's
/// step state is a pure projection of this stream; the server keeps NO
/// per-step scheduling state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DagEventRecord {
    /// Row seq — the SSE `Last-Event-ID` replay cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    pub run_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
    pub at_ms: i64,
}

/// One lost-node-converged DAG run plus the seq of its synthetic terminal
/// `run_finished` event — appended in the SAME transaction as the status
/// flip, so a terminal run can never be left without its final frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvergedDagRun {
    pub record: DagRunRecord,
    pub run_finished_seq: i64,
}
