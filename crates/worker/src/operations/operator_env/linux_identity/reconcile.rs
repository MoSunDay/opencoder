//! Startup and reconnect reconciliation for persistent isolated Linux Operators (02-4).
//!
//! Verifies every registered persistent Operator against live `/etc/passwd`,
//! `/home/<operator>`, and the root-owned `.opencoder-operator-managed` marker.
//! Healthy Operators remain immediately usable; drifted or missing Operators are
//! flagged with an explicit `health_error` (reported via heartbeat / control plane)
//! and blocked fail-closed prior to execution.

use super::sweep;
use crate::layout::DirectoryLayout;
use crate::operations::operator_env::persistent_user::{os, ManagedMarker, MIN_MANAGED_UID};
use opencoder_core::fleet::{OperatorRole, OperatorSpec};
use std::path::Path;

/// Minimal live account observation decoupled from `/etc/passwd` I/O for pure unit tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveAccount {
    pub username: String,
    pub uid: u32,
    pub gid: u32,
    pub home_dir: String,
}

/// Pure reconciliation check for one [`OperatorSpec`] against live host state.
/// Returns `None` when healthy, or `Some(health_error)` listing every detected drift.
pub fn reconcile_operator(
    spec: &OperatorSpec,
    live: Option<&LiveAccount>,
    home_exists: bool,
    marker: Result<Option<&ManagedMarker>, String>,
) -> Option<String> {
    if spec.role == OperatorRole::Root {
        return None;
    }
    let mut issues: Vec<String> = Vec::new();
    match live {
        None => issues.push(format!(
            "linux account '{}' missing from /etc/passwd",
            spec.linux_username
        )),
        Some(acc) => {
            if acc.uid < MIN_MANAGED_UID {
                issues.push(format!(
                    "linux account '{}' has system uid {} < {MIN_MANAGED_UID}",
                    acc.username, acc.uid
                ));
            }
            if let Some(expected_uid) = spec.uid {
                if acc.uid != expected_uid {
                    issues.push(format!(
                        "uid drift: expected {expected_uid}, actual {}",
                        acc.uid
                    ));
                }
            }
            if let Some(expected_gid) = spec.gid {
                if acc.gid != expected_gid {
                    issues.push(format!(
                        "gid drift: expected {expected_gid}, actual {}",
                        acc.gid
                    ));
                }
            }
            if !spec.home_dir.is_empty() && acc.home_dir != spec.home_dir {
                issues.push(format!(
                    "home_dir drift: expected '{}', actual '{}'",
                    spec.home_dir, acc.home_dir
                ));
            }
        }
    }
    if !home_exists {
        issues.push(format!("home directory '{}' missing", spec.home_dir));
    }
    match marker {
        Ok(Some(m)) => {
            if m.operator_id != spec.id || m.linux_username != spec.linux_username {
                issues.push(format!(
                    "managed marker owner mismatch: expected {} ({}), found {} ({})",
                    spec.id, spec.linux_username, m.operator_id, m.linux_username
                ));
            }
        }
        Ok(None) => {
            if home_exists {
                issues.push("managed marker '.opencoder-operator-managed' missing".into());
            }
        }
        Err(err) => issues.push(err),
    }
    (!issues.is_empty()).then(|| issues.join("; "))
}

/// Probe one persistent [`OperatorSpec`] against the live Linux host and update its
/// `health_error` (plus backfill `uid`/`gid` if healthy and previously unset).
pub fn reconcile_live_operator(spec: &mut OperatorSpec) {
    if spec.role == OperatorRole::Root {
        spec.health_error = None;
        return;
    }
    let live = os::passwd_entry(&spec.linux_username).map(|e| LiveAccount {
        username: e.username,
        uid: e.uid,
        gid: e.gid,
        home_dir: e.home_dir,
    });
    let home_path = Path::new(&spec.home_dir);
    let home_exists = !spec.home_dir.is_empty() && home_path.is_dir();
    let marker_owned = if home_exists {
        os::read_managed_marker(home_path).map_err(|e| e.message())
    } else {
        Ok(None)
    };
    let marker_ref = match &marker_owned {
        Ok(opt) => Ok(opt.as_ref()),
        Err(err) => Err(err.clone()),
    };
    spec.health_error = reconcile_operator(spec, live.as_ref(), home_exists, marker_ref);
    if spec.health_error.is_none() {
        if let Some(ref acc) = live {
            spec.uid = Some(acc.uid);
            spec.gid = Some(acc.gid);
            if let Err(err) = super::host_hardening::enforce_operator_home_0700(home_path, acc.uid)
            {
                spec.health_error = Some(err);
            }
        }
    }
}

/// Reconcile a full manifest of persistent Operators against the live Linux host.
pub fn reconcile_manifest(mut operators: Vec<OperatorSpec>) -> Vec<OperatorSpec> {
    operators.retain(|spec| spec.role == OperatorRole::Isolated);
    for spec in &mut operators {
        reconcile_live_operator(spec);
        if let Some(ref err) = spec.health_error {
            tracing::warn!(
                operator_id = %spec.id,
                linux_username = %spec.linux_username,
                error = %err,
                "persistent operator reconciliation detected health drift"
            );
        }
    }
    operators.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    operators
}

/// Startup reconciliation executed during `Worker::open`:
/// 1. Safely sweeps ONLY inactive legacy ephemeral `ocop-*` accounts below `layout.root()`,
///    never touching persistent `/home/<operator>` accounts.
/// 2. Reconciles every locally persisted Operator against `/etc/passwd` + `/home/<op>` + marker.
pub fn reconcile_startup(
    layout: &DirectoryLayout,
    persisted: Vec<OperatorSpec>,
) -> Vec<OperatorSpec> {
    if super::ensure_capability().is_ok() {
        sweep::sweep_stale(layout);
    }
    reconcile_manifest(persisted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::fleet::EgressPolicy;

    fn sample_spec() -> OperatorSpec {
        OperatorSpec {
            id: "op-01TEST".into(),
            node_id: "node04".into(),
            name: "alice".into(),
            role: OperatorRole::Isolated,
            linux_username: "op-alice".into(),
            uid: Some(1501),
            gid: Some(1501),
            home_dir: "/home/op-alice".into(),
            path_grants: vec![],
            egress_policy: EgressPolicy::DenyAll,
            enabled: true,
            health_error: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn sample_marker() -> ManagedMarker {
        ManagedMarker {
            version: 1,
            operator_id: "op-01TEST".into(),
            node_id: "node04".into(),
            linux_username: "op-alice".into(),
            uid: 1501,
            gid: 1501,
            home_dir: "/home/op-alice".into(),
            enabled: true,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn sample_live() -> LiveAccount {
        LiveAccount {
            username: "op-alice".into(),
            uid: 1501,
            gid: 1501,
            home_dir: "/home/op-alice".into(),
        }
    }

    #[test]
    fn healthy_persistent_operator_reconciles_clean() {
        let spec = sample_spec();
        let live = sample_live();
        let marker = sample_marker();
        assert_eq!(
            reconcile_operator(&spec, Some(&live), true, Ok(Some(&marker))),
            None
        );
    }

    #[test]
    fn detects_uid_gid_and_home_dir_drift() {
        let spec = sample_spec();
        let drifted = LiveAccount {
            username: "op-alice".into(),
            uid: 1999,
            gid: 2000,
            home_dir: "/home/moved-alice".into(),
        };
        let marker = sample_marker();
        let err = reconcile_operator(&spec, Some(&drifted), true, Ok(Some(&marker)))
            .expect("drift must be flagged");
        assert!(
            err.contains("uid drift: expected 1501, actual 1999"),
            "{err}"
        );
        assert!(
            err.contains("gid drift: expected 1501, actual 2000"),
            "{err}"
        );
        assert!(err.contains("home_dir drift"), "{err}");
    }

    #[test]
    fn detects_missing_account_missing_home_and_missing_or_mismatched_marker() {
        let spec = sample_spec();
        let err_missing = reconcile_operator(&spec, None, false, Ok(None)).unwrap();
        assert!(
            err_missing.contains("missing from /etc/passwd"),
            "{err_missing}"
        );
        assert!(
            err_missing.contains("home directory '/home/op-alice' missing"),
            "{err_missing}"
        );

        let live = sample_live();
        let err_no_marker = reconcile_operator(&spec, Some(&live), true, Ok(None)).unwrap();
        assert!(err_no_marker.contains("managed marker"), "{err_no_marker}");

        let mut wrong_marker = sample_marker();
        wrong_marker.operator_id = "op-OTHER".into();
        let err_mismatch =
            reconcile_operator(&spec, Some(&live), true, Ok(Some(&wrong_marker))).unwrap();
        assert!(err_mismatch.contains("owner mismatch"), "{err_mismatch}");
    }
}
