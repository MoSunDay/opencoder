//! Built-in unrestricted `root` Operator execution channel and node metadata reporting.
//!
//! Every Linux node exposes an implicit `<node_id>:root` Operator (`uid=0`, `HOME=/root`,
//! node-configured `workdir`, `egress_policy="full"`, `run_as=None`). Executions bound to
//! `OperatorRole::Root` skip per-execution isolated directories, frozen config/skill rewrites,
//! ephemeral `useradd`/`chown`, and terminal `userdel` teardown.

use super::OperatorEnvironment;
use opencoder_core::fleet::{
    Assignment, EbpfHealth, OperatorNodeReport, OperatorRole, OperatorSpec, OperatorSummary,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Isolated per-execution home/workspace layout (legacy + ephemeral isolated runs).
pub const OPERATOR_ENV_VERSION_EPHEMERAL: u64 = 1;
/// Built-in unrestricted `root` Operator channel (`uid=0`, `HOME=/root`, node `workdir`).
pub const OPERATOR_ENV_VERSION_ROOT: u64 = 2;
/// Persistent 1-user = 1-Operator channel (`/home/<user>`, fixed UID, never userdel on session end).
pub const OPERATOR_ENV_VERSION_PERSISTENT: u64 = 3;

/// Execution environment channel selected for an operator execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OperatorEnvKind {
    /// Per-execution private `home` / `workspace` under the node execution directory.
    #[default]
    EphemeralIsolated,
    /// Built-in unrestricted `root` Operator (`run_as = None`, `HOME=/root`, node `workdir`).
    Root,
    /// Persistent 1-user = 1-Operator isolated channel (`HOME=/home/<user>`, fixed UID/GID).
    PersistentIsolated,
}

/// Resolve the home directory for a `root` Operator (`spec.home_dir` or `/root`).
pub fn root_home_dir(spec: Option<&OperatorSpec>) -> PathBuf {
    spec.map(|s| s.home_dir.trim())
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
}

/// Returns `true` when `spec` selects the built-in unrestricted `root` Operator.
pub fn is_root_spec(spec: Option<&OperatorSpec>) -> bool {
    spec.is_some_and(|s| s.role == OperatorRole::Root)
}

/// Returns `true` when a persisted execution record runs on the built-in `root` channel.
pub fn is_root_record_parts(spec: Option<&OperatorSpec>, annotations: &Value) -> bool {
    is_root_spec(spec)
        || annotations.get("operator_role").and_then(Value::as_str) == Some("root")
        || annotations
            .get("operator_environment_version")
            .and_then(Value::as_u64)
            == Some(OPERATOR_ENV_VERSION_ROOT)
}

/// Convenience helper checking a complete [`Assignment`] and its persisted annotations.
pub fn is_root_record(assignment: &Assignment, annotations: &Value) -> bool {
    let spec = assignment.operator_spec().ok().flatten();
    is_root_record_parts(spec.as_ref(), annotations)
}

/// Returns `true` when `spec` selects a persistent isolated Linux Operator.
pub fn is_persistent_spec(spec: Option<&OperatorSpec>) -> bool {
    spec.is_some_and(|s| s.role == OperatorRole::Isolated)
}

/// Returns `true` when a persisted execution record runs on a persistent isolated Operator.
pub fn is_persistent_record_parts(spec: Option<&OperatorSpec>, annotations: &Value) -> bool {
    is_persistent_spec(spec)
        || annotations
            .get("operator_environment_version")
            .and_then(Value::as_u64)
            == Some(OPERATOR_ENV_VERSION_PERSISTENT)
}

/// Convenience helper checking whether a journal record belongs to a persistent isolated Operator.
pub fn is_persistent_record(assignment: &Assignment, annotations: &Value) -> bool {
    let spec = assignment.operator_spec().ok().flatten();
    is_persistent_record_parts(spec.as_ref(), annotations)
}

/// Materialize the unrestricted `root` Operator environment without touching disk or
/// invoking `useradd`/`chown`.
pub fn materialize_root(spec: &OperatorSpec, node_workdir: &Path) -> OperatorEnvironment {
    OperatorEnvironment {
        home: root_home_dir(Some(spec)),
        workspace: node_workdir.to_path_buf(),
        run_as: None,
        kind: OperatorEnvKind::Root,
    }
}

/// Build record annotations for a freshly created `ExecutionKind::Operator` execution.
pub fn annotations_for(
    environment: &Option<OperatorEnvironment>,
    shared_workspace: Value,
    operator_id: Option<&str>,
) -> Value {
    match environment.as_ref().map(|env| env.kind) {
        Some(OperatorEnvKind::Root) => json!({
            "operator_environment_version": OPERATOR_ENV_VERSION_ROOT,
            "operator_role": "root",
            "operator_id": operator_id,
            "brain_workspace": shared_workspace,
            "operator_identity": Value::Null,
        }),
        Some(OperatorEnvKind::PersistentIsolated) => {
            let env = environment.as_ref().expect("present");
            json!({
                "operator_environment_version": OPERATOR_ENV_VERSION_PERSISTENT,
                "operator_role": "isolated",
                "operator_id": operator_id,
                "operator_home": env.home.to_string_lossy(),
                "operator_workspace": env.workspace.to_string_lossy(),
                "brain_workspace": shared_workspace,
                "operator_identity": super::identity_annotation(environment),
            })
        }
        _ => json!({
            "operator_environment_version": OPERATOR_ENV_VERSION_EPHEMERAL,
            "brain_workspace": shared_workspace,
            "operator_identity": super::identity_annotation(environment),
        }),
    }
}

/// Build record annotations for a forked operator conversation.
pub fn fork_annotations_for(
    environment: &Option<OperatorEnvironment>,
    operator_id: Option<&str>,
) -> Value {
    match environment {
        Some(env) if env.kind == OperatorEnvKind::Root => json!({
            "operator_environment_version": OPERATOR_ENV_VERSION_ROOT,
            "operator_role": "root",
            "operator_id": operator_id,
            "operator_identity": Value::Null,
        }),
        Some(env) if env.kind == OperatorEnvKind::PersistentIsolated => json!({
            "operator_environment_version": OPERATOR_ENV_VERSION_PERSISTENT,
            "operator_role": "isolated",
            "operator_id": operator_id,
            "operator_home": env.home.to_string_lossy(),
            "operator_workspace": env.workspace.to_string_lossy(),
            "operator_identity": super::identity_annotation(environment),
        }),
        Some(_) => json!({
            "operator_environment_version": OPERATOR_ENV_VERSION_EPHEMERAL,
            "operator_identity": super::identity_annotation(environment),
        }),
        None => Value::Null,
    }
}

/// Built-in `root` Operator summary reported in every registration and heartbeat snapshot.
pub fn builtin_root_summary(node_id: &str) -> OperatorSummary {
    OperatorSpec::builtin_root(node_id, 0).summary()
}

/// Node-level Operators report (always includes built-in `root`).
pub fn node_operators_report(node_id: &str) -> OperatorNodeReport {
    OperatorNodeReport {
        operators: vec![builtin_root_summary(node_id)],
        ebpf_health: EbpfHealth::default(),
    }
}

/// Live node status response for the built-in `root` Operator (`maintenance: operator_status`).
pub fn builtin_root_status(node_id: &str, home_dir: Option<&str>) -> Value {
    let spec = OperatorSpec::builtin_root(node_id, 0);
    let home = home_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&spec.home_dir);
    #[cfg(unix)]
    let running_as_root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let running_as_root = false;
    json!({
        "id": spec.id,
        "node_id": node_id,
        "name": spec.name,
        "role": "root",
        "linux_username": "root",
        "uid": 0,
        "gid": 0,
        "home_dir": home,
        "home_exists": Path::new(home).is_dir(),
        "egress_mode": "full",
        "egress_policy": "full",
        "running_as_root": running_as_root,
        "ebpf_health": EbpfHealth::default(),
        "health_error": Value::Null,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::fleet::EgressMode;

    #[test]
    fn builtin_root_summary_exposes_unrestricted_metadata() {
        let summary = builtin_root_summary("node04");
        assert_eq!(summary.id, "op-root-node04");
        assert_eq!(summary.node_id, "node04");
        assert_eq!(summary.name, "root");
        assert_eq!(summary.role, OperatorRole::Root);
        assert_eq!(summary.linux_username, "root");
        assert_eq!(summary.uid, Some(0));
        assert_eq!(summary.home_dir, "/root");
        assert_eq!(summary.egress_mode, EgressMode::Full);
        assert!(summary.enabled);
        assert!(summary.health_error.is_none());
    }

    #[test]
    fn materialize_root_uses_root_home_node_workdir_and_no_privilege_drop() {
        let spec = OperatorSpec::builtin_root("node04", 1);
        let workdir = Path::new("/srv/opencoder/work");
        let env = materialize_root(&spec, workdir);
        assert_eq!(env.home, PathBuf::from("/root"));
        assert_eq!(env.workspace, PathBuf::from("/srv/opencoder/work"));
        assert!(env.run_as.is_none());
        assert_eq!(env.kind, OperatorEnvKind::Root);

        let ann = annotations_for(&Some(env), Value::Null, Some(&spec.id));
        assert_eq!(
            ann["operator_environment_version"],
            OPERATOR_ENV_VERSION_ROOT
        );
        assert_eq!(ann["operator_role"], "root");
        assert!(ann["operator_identity"].is_null());
        assert!(is_root_record_parts(None, &ann));
    }
}
