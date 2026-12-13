//! Atomic node-local manifest (`<data_dir>/operators.json`) of persistent isolated
//! Operators provisioned on this node, used for immediate startup reconciliation
//! before control-plane sync arrives.

use anyhow::{Context, Result};
use opencoder_core::fleet::{OperatorRole, OperatorSpec};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const REGISTRY_FILE: &str = "operators.json";

pub fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REGISTRY_FILE)
}

/// Load the node-local persistent Operator manifest (`Vec::new()` if absent).
pub fn load(data_dir: &Path) -> Vec<OperatorSpec> {
    let path = registry_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<OperatorSpec>>(&raw) {
        Ok(list) => list
            .into_iter()
            .filter(|spec| spec.role == OperatorRole::Isolated)
            .collect(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to parse local operators.json; starting empty");
            Vec::new()
        }
    }
}

/// Atomically write the node-local persistent Operator manifest (`0600`).
pub fn save(data_dir: &Path, operators: &[OperatorSpec]) -> Result<()> {
    fs::create_dir_all(data_dir)?;
    let path = registry_path(data_dir);
    let tmp = data_dir.join(format!("{REGISTRY_FILE}.{}.tmp", ulid::Ulid::new()));
    let isolated: Vec<&OperatorSpec> = operators
        .iter()
        .filter(|spec| spec.role == OperatorRole::Isolated)
        .collect();
    let body = serde_json::to_string_pretty(&isolated)?;
    {
        let mut file = opencoder_core::platform::fs::create_private_file(&tmp)
            .with_context(|| format!("create {}", tmp.display()))?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &path).with_context(|| format!("publish {}", path.display()))?;
    Ok(())
}

/// Upsert one persistent `OperatorSpec` into an in-memory slice (keyed by `id`).
pub fn upsert_in_list(list: &mut Vec<OperatorSpec>, spec: OperatorSpec) {
    if spec.role != OperatorRole::Isolated {
        return;
    }
    if let Some(existing) = list.iter_mut().find(|item| item.id == spec.id) {
        *existing = spec;
    } else {
        list.push(spec);
    }
    list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
}

/// Remove one persistent Operator from an in-memory slice by `id`.
pub fn remove_from_list(list: &mut Vec<OperatorSpec>, id: &str) {
    list.retain(|item| item.id != id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::fleet::EgressPolicy;

    fn sample(id: &str, name: &str) -> OperatorSpec {
        OperatorSpec {
            id: id.into(),
            node_id: "node04".into(),
            name: name.into(),
            role: OperatorRole::Isolated,
            linux_username: format!("op-{name}"),
            uid: Some(1500),
            gid: Some(1500),
            home_dir: format!("/home/op-{name}"),
            path_grants: vec![],
            egress_policy: EgressPolicy::DenyAll,
            enabled: true,
            health_error: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn local_registry_round_trips_and_upserts_deterministically() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_empty());

        let mut list = Vec::new();
        upsert_in_list(&mut list, sample("op-2", "bob"));
        upsert_in_list(&mut list, sample("op-1", "alice"));
        save(dir.path(), &list).unwrap();

        let loaded = load(dir.path());
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name, "alice");
        assert_eq!(loaded[1].name, "bob");

        remove_from_list(&mut list, "op-1");
        save(dir.path(), &list).unwrap();
        let reloaded = load(dir.path());
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, "op-2");
    }
}
