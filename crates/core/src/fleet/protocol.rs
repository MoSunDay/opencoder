use super::{
    paging::{ArtifactRequest, DetailFieldRequest, EventPayloadRequest, MessageCursor},
    IndexReportEnvelope,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Versioned fleet transport with immutable execution configuration.
pub const PROTOCOL_VERSION: u32 = 11;
/// Lowest node protocol accepted by a control plane at [`PROTOCOL_VERSION`].
/// Protocol 10 -> 11 only added `#[serde(default)]` optional memory fields on
/// `NodeSnapshot`, which the scheduler treats as unknown (`None`).
pub const MIN_PROTOCOL_VERSION: u32 = 10;
pub const HEARTBEAT_MS: u64 = 5_000;
pub const STALE_MS: i64 = 20_000;
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// Baseline WebSocket frame write timeout for small control frames.
pub const FRAME_WRITE_TIMEOUT_FLOOR_SECS: u64 = 5;
/// Upper bound for frame write timeouts on large (up to 37 MiB) image frames.
pub const FRAME_WRITE_TIMEOUT_CAP_SECS: u64 = 90;
/// Conservative minimum link throughput assumed when scaling write timeouts.
pub const FRAME_WRITE_MIN_BYTES_PER_SEC: usize = 512 * 1024;

/// Whether a node advertising `version` can speak to this server.
pub fn protocol_compatible(version: u32) -> bool {
    (MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&version)
}

/// Write deadline for one WebSocket frame of `bytes` payload.
/// Small frames keep the 5s dead-peer floor; multi-megabyte image frames get
/// proportional headroom (capped at 90s) so moderate links do not tear down
/// the node channel mid-transfer.
pub fn frame_write_timeout(bytes: usize) -> std::time::Duration {
    let extra = (bytes / FRAME_WRITE_MIN_BYTES_PER_SEC) as u64;
    let secs = FRAME_WRITE_TIMEOUT_FLOOR_SECS
        .saturating_add(extra)
        .min(FRAME_WRITE_TIMEOUT_CAP_SECS);
    std::time::Duration::from_secs(secs)
}
/// Body limit for session requests that may carry image attachments:
/// 6 × 4 MiB decoded base64 ≈ 32 MiB plus JSON overhead. Shared by the web
/// API and the control-plane adapters so both entrypoints agree.
pub const MAX_IMAGE_BODY_BYTES: usize = 36 * 1024 * 1024;
/// Server→node command frame capacity: a serialized image-attachment
/// command (body plus envelope) must fit in one websocket frame.
pub const MAX_COMMAND_BYTES: usize = MAX_IMAGE_BODY_BYTES + 1024 * 1024;
/// Node→server reply frame capacity: command results (e.g. a transcript
/// page carrying image data URIs) share the same single-frame budget.
pub const MAX_REPLY_BYTES: usize = MAX_COMMAND_BYTES;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionKind {
    Brain,
    Agent,
    Dag,
    Team,
    Todos,
    Project,
    Maintenance,
    Operator,
    System,
}

impl ExecutionKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Brain => "brain",
            Self::Agent => "agent",
            Self::Dag => "dag",
            Self::Team => "team",
            Self::Todos => "todos",
            Self::Project => "project",
            Self::Maintenance => "maintenance",
            Self::Operator => "operator",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Pending,
    Running,
    Idle,
    Cancelling,
    Interrupted,
    Done,
    Error,
    Cancelled,
}

impl ExecutionStatus {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Done | Self::Error | Self::Cancelled)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Idle => "idle",
            Self::Cancelling => "cancelling",
            Self::Interrupted => "interrupted",
            Self::Done => "done",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

/// The entire persistent server-side execution record. Do not add detail fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionIndex {
    pub id: String,
    pub created_at: i64,
    pub kind: ExecutionKind,
    pub node_id: String,
    pub status: ExecutionStatus,
}

/// Stable identity used when the control plane asks the owning node for data.
/// The kind is explicit so neither side has to infer routing from an ID prefix.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionRef {
    pub id: String,
    pub kind: ExecutionKind,
}

impl ExecutionIndex {
    pub fn execution_ref(&self) -> ExecutionRef {
        ExecutionRef {
            id: self.id.clone(),
            kind: self.kind,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateExecution {
    pub id: String,
    pub kind: ExecutionKind,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub node_id: Option<String>,
}

impl CreateExecution {
    /// Optional target Operator ID embedded in `input["operator_id"]`.
    pub fn operator_id(&self) -> Option<&str> {
        self.input.get("operator_id").and_then(Value::as_str)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id) || !self.id.starts_with(&format!("{}-", self.kind.prefix())) {
            return Err(format!(
                "id must start with {}- and contain only letters, digits, '-' or '_'",
                self.kind.prefix()
            ));
        }
        if self.node_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err("invalid node_id".into());
        }
        if let Some(raw) = self.input.get("operator_id") {
            if !raw.is_null() {
                let Some(op_id) = raw.as_str() else {
                    return Err("invalid operator_id".into());
                };
                if !valid_id(op_id) {
                    return Err("invalid operator_id".into());
                }
            }
        }
        Ok(())
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_context: Option<super::PrivateExecutionContext>,
    #[serde(default)]
    pub runtime: Option<Box<crate::harness::RuntimeSettings>>,
    #[serde(default)]
    pub codex: Option<Box<crate::harness::CodexSettings>>,
    pub index: ExecutionIndex,
    pub request: CreateExecution,
    #[serde(default)]
    pub definition: Option<Value>,
}

impl Assignment {
    /// Read the frozen [`super::OperatorSpec`] embedded in `definition`, if any.
    pub fn operator_spec(&self) -> Result<Option<super::OperatorSpec>, serde_json::Error> {
        super::operator::operator_spec_from_definition(self.definition.as_ref())
    }

    /// Freeze an [`super::OperatorSpec`] into `definition["operator_spec"]`.
    pub fn set_operator_spec(
        &mut self,
        spec: &super::OperatorSpec,
    ) -> Result<(), serde_json::Error> {
        let encoded = serde_json::to_value(spec)?;
        match self.definition.as_mut() {
            Some(Value::Object(map)) => {
                map.insert("operator_spec".into(), encoded);
            }
            _ => {
                self.definition = Some(serde_json::json!({ "operator_spec": encoded }));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionCommand {
    pub action: String,
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeAdmissionCommand {
    Freeze,
    Reopen,
    Status,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRegistration {
    pub protocol_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub maintenance_agent_id: String,
    pub kinds: Vec<ExecutionKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeSnapshot {
    #[serde(default)]
    pub pending_runs: u64,
    #[serde(default)]
    pub queue_order: super::QueueOrder,
    pub generation: String,
    pub sequence: u64,
    pub cpu_capacity: f64,
    /// `None` = unknown (older node, failed probe): it never means zero.
    #[serde(default)]
    pub memory_capacity_bytes: Option<u64>,
    #[serde(default)]
    pub memory_available_bytes: Option<u64>,
    pub active_agent_loops: u64,
    pub active_runs: u64,
    pub max_runs: u64,
    pub ready: bool,
    #[serde(default)]
    pub resource_error: Option<String>,
    /// Live Operators reported by this node (always includes built-in `root`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operators: Vec<super::OperatorSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeView {
    #[serde(flatten)]
    pub registration: NodeRegistration,
    pub online: bool,
    pub last_seen_at: i64,
    pub snapshot: Option<NodeSnapshot>,
    pub reserved_loops: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum NodeOperation {
    Brain {
        execution: ExecutionRef,
        action: String,
        #[serde(default)]
        input: Value,
    },
    Admission {
        command: NodeAdmissionCommand,
    },
    Create {
        assignment: Assignment,
    },
    Inspect {
        execution: ExecutionRef,
    },
    /// Return only the durable request receipt, without loading execution detail.
    AcceptedRequest {
        execution: ExecutionRef,
    },
    Command {
        execution: ExecutionRef,
        command: ExecutionCommand,
    },
    Events {
        execution: ExecutionRef,
        after: i64,
    },
    EventPayload {
        request: EventPayloadRequest,
    },
    DetailField {
        request: DetailFieldRequest,
    },
    Messages {
        execution: ExecutionRef,
        #[serde(default)]
        cursor: MessageCursor,
    },
    TodoItems {
        execution: ExecutionRef,
        #[serde(default)]
        after_ordinal: Option<i64>,
    },
    ProjectRuns {
        execution: ExecutionRef,
        #[serde(default)]
        before_version: Option<i64>,
    },
    TeamTurns {
        execution: ExecutionRef,
        #[serde(default)]
        after_turn: u32,
    },
    DagInstances {
        execution: ExecutionRef,
        step: String,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        offset: usize,
        limit: usize,
    },
    DagInstanceEvents {
        execution: ExecutionRef,
        step: String,
        index: usize,
        #[serde(default)]
        after: i64,
    },
    DagSteps {
        execution: ExecutionRef,
        #[serde(default)]
        step: Option<String>,
    },
    /// One DAG step's event stream: the step's child session for `agent`
    /// steps, otherwise the run session filtered down to this step.
    DagStepEvents {
        execution: ExecutionRef,
        step: String,
        #[serde(default)]
        after: i64,
    },
    Artifact {
        request: ArtifactRequest,
    },
    /// Batch-read session summaries for many executions on one node in one RPC.
    BatchSummaries {
        executions: Vec<ExecutionRef>,
    },
    /// Structured local maintenance; execution control uses Command with an ID.
    Maintenance {
        command: ExecutionCommand,
    },
}

impl NodeOperation {
    /// Queries do not change execution inventory. Mutations still publish load
    /// before their reply; periodic and revision-driven reports remain active.
    pub fn refreshes_inventory(&self) -> bool {
        match self {
            Self::Brain { .. }
            | Self::Admission { .. }
            | Self::Create { .. }
            | Self::Command { .. }
            | Self::Maintenance { .. } => true,
            Self::Inspect { .. }
            | Self::AcceptedRequest { .. }
            | Self::Events { .. }
            | Self::EventPayload { .. }
            | Self::DetailField { .. }
            | Self::Messages { .. }
            | Self::TodoItems { .. }
            | Self::ProjectRuns { .. }
            | Self::TeamTurns { .. }
            | Self::DagInstances { .. }
            | Self::DagInstanceEvents { .. }
            | Self::DagSteps { .. }
            | Self::DagStepEvents { .. }
            | Self::Artifact { .. }
            | Self::BatchSummaries { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcReply {
    pub status: u16,
    pub body: Value,
}

impl RpcReply {
    pub fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }
    pub fn error(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            body: serde_json::json!({"error": message.into()}),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    Call {
        request_id: String,
        operation: NodeOperation,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeFrame {
    Brain {
        execution: ExecutionRef,
        action: String,
        input: Value,
    },
    Hello {
        registration: NodeRegistration,
        snapshot: NodeSnapshot,
    },
    Snapshot {
        snapshot: NodeSnapshot,
    },
    IndexReport {
        report: IndexReportEnvelope,
    },
    Reply {
        request_id: String,
        reply: RpcReply,
    },
    /// Coalesced push wakeup: execution has persisted events up to `latest_seq`.
    ExecutionEventNotice {
        execution_id: String,
        latest_seq: i64,
    },
}

/// One team member: the member *is* an agent (identity = agent name).
/// `capabilities` is not user input — the control plane freezes the agent's
/// brain-bound capability summaries into the pinned definition at resolve
/// time (`serde(default)` keeps the minimal `{agent}` wire shape legal).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamMember {
    pub agent: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamDefinition {
    pub name: String,
    pub captain: String,
    pub members: Vec<TeamMember>,
    /// Optional placement hint in bytes; see `scheduling::memory_fits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_estimate_bytes: Option<u64>,
}

impl TeamDefinition {
    /// Validate and canonicalize in place. Member agent names and the
    /// captain are trimmed first — mirroring brain bind's trim-on-store —
    /// so every consumer (capability resolve, worker member keying, the
    /// SPA echo) agrees on one agent key. Without this a padded name
    /// validated but matched nothing at resolve time, freezing an empty
    /// capability snapshot; names that collide only after trimming are
    /// caught by the duplicate check.
    pub fn validate(&mut self) -> Result<(), String> {
        self.captain = self.captain.trim().to_string();
        for member in &mut self.members {
            member.agent = member.agent.trim().to_string();
        }
        let agents: std::collections::HashSet<_> = self.members.iter().map(|m| &m.agent).collect();
        if !valid_id(&self.name)
            || !self.name.as_bytes()[0].is_ascii_alphanumeric()
            || self
                .name
                .bytes()
                .any(|b| !(b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
            || self.name == "system"
            || self.members.is_empty()
            || agents.len() != self.members.len()
            || !agents.contains(&self.captain)
            || self.members.iter().any(|m| m.agent.is_empty())
        {
            return Err("team requires a unique non-empty agent per member and a captain belonging to the team; the team name 'system' is reserved".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityTarget {
    pub kind: ExecutionKind,
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_outputs: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Project the new variant into plain data so the round-trip assertions
    /// do not need `PartialEq` on the whole operation enum.
    fn describe_step_events(operation: NodeOperation) -> Option<(String, String, i64)> {
        match operation {
            NodeOperation::DagStepEvents {
                execution,
                step,
                after,
            } => Some((execution.id, step, after)),
            _ => None,
        }
    }

    #[test]
    fn execution_reference_preserves_explicit_kind() {
        let index = ExecutionIndex {
            id: "agent-example".into(),
            created_at: 7,
            kind: ExecutionKind::Agent,
            node_id: "node-a".into(),
            status: ExecutionStatus::Running,
        };

        assert_eq!(
            index.execution_ref(),
            ExecutionRef {
                id: "agent-example".into(),
                kind: ExecutionKind::Agent,
            }
        );
    }

    #[test]
    fn team_definition_accepts_the_minimal_agent_shape() {
        let mut team: TeamDefinition = serde_json::from_value(serde_json::json!({
            "name": "release", "captain": "act",
            "members": [{"agent": "act"}, {"agent": "plan", "capabilities": ["db 迁移"]}]
        }))
        .unwrap();
        assert!(team.validate().is_ok());
        assert!(team.members[0].capabilities.is_empty());
        assert_eq!(team.members[1].capabilities, vec!["db 迁移"]);
        // Legacy member fields (id/role) are ignored on deserialize.
        let mut legacy: TeamDefinition = serde_json::from_value(serde_json::json!({
            "name": "release", "captain": "act",
            "members": [{"id": "m1", "agent": "act", "role": "captain"}]
        }))
        .unwrap();
        assert!(legacy.validate().is_ok());
    }

    #[test]
    fn team_definition_rejects_duplicate_blank_and_foreign_captain() {
        for body in [
            serde_json::json!({"name":"t","captain":"act","members":[{"agent":"act"},{"agent":"act"}]}),
            serde_json::json!({"name":"t","captain":"act","members":[{"agent":"act"},{"agent":"  "}]}),
            serde_json::json!({"name":"t","captain":"plan","members":[{"agent":"act"}]}),
            serde_json::json!({"name":"t","captain":"act","members":[]}),
            serde_json::json!({"name":"system","captain":"act","members":[{"agent":"act"}]}),
        ] {
            let mut team: TeamDefinition = serde_json::from_value(body).unwrap();
            assert!(team.validate().is_err(), "{team:?}");
        }
    }

    #[test]
    fn team_definition_trims_padded_member_and_captain_names() {
        let mut team: TeamDefinition = serde_json::from_value(serde_json::json!({
            "name": "release", "captain": " plan ",
            "members": [{"agent": " act "}, {"agent": "plan"}]
        }))
        .unwrap();
        assert!(team.validate().is_ok());
        assert_eq!(team.captain, "plan");
        assert_eq!(team.members[0].agent, "act");

        // Names that collide only after trimming are duplicates, not twins
        // that would key two worker sessions apart.
        let mut twins: TeamDefinition = serde_json::from_value(serde_json::json!({
            "name": "release", "captain": "act", "members": [{"agent": "act"}, {"agent": " act "}]
        }))
        .unwrap();
        assert!(twins.validate().is_err(), "{twins:?}");
    }

    #[test]
    fn wire_index_requires_kind() {
        let missing_kind = serde_json::json!({
            "id": "agent-example",
            "created_at": 7,
            "node_id": "node-a",
            "status": "running"
        });
        assert!(serde_json::from_value::<ExecutionIndex>(missing_kind).is_err());

        let operation = NodeOperation::Inspect {
            execution: ExecutionRef {
                id: "agent-example".into(),
                kind: ExecutionKind::Agent,
            },
        };
        assert_eq!(
            serde_json::to_value(operation).unwrap(),
            serde_json::json!({
                "operation": "inspect",
                "execution": {"id": "agent-example", "kind": "agent"}
            })
        );
    }

    #[test]
    fn dag_step_events_wire_shape_is_additive() {
        let operation = NodeOperation::DagStepEvents {
            execution: ExecutionRef {
                id: "dag-run-1".into(),
                kind: ExecutionKind::Dag,
            },
            step: "fetch".into(),
            after: 12,
        };
        let wire = serde_json::to_value(&operation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "operation": "dag_step_events",
                "execution": {"id": "dag-run-1", "kind": "dag"},
                "step": "fetch",
                "after": 12
            })
        );
        assert_eq!(
            serde_json::from_value::<NodeOperation>(wire)
                .map(describe_step_events)
                .unwrap(),
            Some(("dag-run-1".to_string(), "fetch".to_string(), 12))
        );

        // Backward compatible: a caller that omits `after` starts from 0, and
        // the pre-existing `dag_steps` wire shape is untouched.
        let defaulted = serde_json::from_value::<NodeOperation>(serde_json::json!({
            "operation": "dag_step_events",
            "execution": {"id": "dag-run-1", "kind": "dag"},
            "step": "fetch"
        }))
        .map(describe_step_events)
        .unwrap();
        assert_eq!(
            defaulted,
            Some(("dag-run-1".to_string(), "fetch".to_string(), 0))
        );
        assert_eq!(
            serde_json::to_value(NodeOperation::DagSteps {
                execution: ExecutionRef {
                    id: "dag-run-1".into(),
                    kind: ExecutionKind::Dag,
                },
                step: None,
            })
            .unwrap(),
            serde_json::json!({
                "operation": "dag_steps",
                "execution": {"id": "dag-run-1", "kind": "dag"},
                "step": null
            })
        );
        // A step is mandatory: without it the operation is not decodable.
        assert!(serde_json::from_value::<NodeOperation>(serde_json::json!({
            "operation": "dag_step_events",
            "execution": {"id": "dag-run-1", "kind": "dag"}
        }))
        .is_err());
    }

    #[test]
    fn protocol_compatibility_accepts_v10_and_v11_only() {
        assert!(!protocol_compatible(4));
        assert!(!protocol_compatible(9));
        assert!(protocol_compatible(10));
        assert!(protocol_compatible(11));
        assert!(!protocol_compatible(12));
    }

    #[test]
    fn frame_write_timeout_scales_for_large_payloads_and_caps() {
        assert_eq!(
            frame_write_timeout(0).as_secs(),
            FRAME_WRITE_TIMEOUT_FLOOR_SECS
        );
        assert_eq!(
            frame_write_timeout(128 * 1024).as_secs(),
            FRAME_WRITE_TIMEOUT_FLOOR_SECS
        );
        assert_eq!(frame_write_timeout(2 * 1024 * 1024).as_secs(), 9);
        assert_eq!(frame_write_timeout(MAX_COMMAND_BYTES).as_secs(), 79);
        assert_eq!(
            frame_write_timeout(usize::MAX).as_secs(),
            FRAME_WRITE_TIMEOUT_CAP_SECS
        );
    }
}
