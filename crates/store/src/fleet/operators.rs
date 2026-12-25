//! Control-plane Operator registry (`fleet_definitions` kind=`node_operator`)
//! and execution-to-operator binding (`fleet_definitions` kind=`execution_operator`).
//!
//! Stored inside the established `fleet_definitions` table so upgrading servers
//! NEVER bump `PRAGMA schema_version` on a live shared `fleet.db` during
//! zero-downtime release handoffs, and the five-column `execution_index` table
//! keeps its strict contract untouched.

use super::records::decode_index;
use super::{FleetConnection, FleetStore};
use anyhow::{anyhow, bail, Context, Result};
use opencoder_core::fleet::{
    root_operator_id, ExecutionIndex, ExecutionKind, OperatorRole, OperatorSpec,
};
use opencoder_database::busy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use turso::params;

pub(super) const KIND_NODE_OPERATOR: &str = "node_operator";
pub(super) const KIND_EXECUTION_OPERATOR: &str = "execution_operator";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExecutionOperatorBinding {
    operator_id: String,
    node_id: String,
    created_at: i64,
}

pub(super) async fn ensure_root_in_tx(conn: &turso::Connection, node_id: &str) -> Result<()> {
    let id = root_operator_id(node_id);
    if read_operator(conn, &id).await?.is_some() {
        return Ok(());
    }
    let now_ms = opencoder_core::message::now_ms();
    let root = OperatorSpec::builtin_root(node_id, now_ms);
    let body = serde_json::to_string(&root)?;
    opencoder_database::execute_cached(
        conn,
        "INSERT OR IGNORE INTO fleet_definitions (kind, id, body) VALUES (?1, ?2, ?3)",
        params![KIND_NODE_OPERATOR, id, body],
    )
    .await
    .context("ensure built-in root operator")?;
    Ok(())
}

fn decode_operator(body: String) -> Result<OperatorSpec> {
    serde_json::from_str(&body).context("decode node_operator definition")
}

async fn read_operator(conn: &turso::Connection, id: &str) -> Result<Option<OperatorSpec>> {
    let mut rows = opencoder_database::query_cached(
        conn,
        "SELECT body FROM fleet_definitions WHERE kind=?1 AND id=?2",
        params![KIND_NODE_OPERATOR, id],
    )
    .await?;
    rows.next()
        .await?
        .map(|row| decode_operator(row.get::<String>(0)?))
        .transpose()
}

async fn list_all_operators(conn: &turso::Connection) -> Result<Vec<OperatorSpec>> {
    let mut rows = opencoder_database::query_cached(
        conn,
        "SELECT body FROM fleet_definitions WHERE kind=?1",
        [KIND_NODE_OPERATOR],
    )
    .await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(decode_operator(row.get::<String>(0)?)?);
    }
    Ok(out)
}

fn sort_operators(ops: &mut [OperatorSpec]) {
    ops.sort_by(|a, b| {
        let ra = u8::from(a.role != OperatorRole::Root);
        let rb = u8::from(b.role != OperatorRole::Root);
        a.node_id
            .cmp(&b.node_id)
            .then_with(|| ra.cmp(&rb))
            .then_with(|| a.name.cmp(&b.name))
    });
}

impl FleetConnection {
    pub async fn ensure_root_operator(&self, node_id: &str) -> Result<OperatorSpec> {
        busy::run_tx(&self.conn, "BEGIN IMMEDIATE", || async {
            ensure_root_in_tx(&self.conn, node_id).await
        })
        .await?;
        let id = root_operator_id(node_id);
        self.get_operator(&id)
            .await?
            .ok_or_else(|| anyhow!("built-in root operator missing after ensure: {id}"))
    }

    pub async fn upsert_operator(&self, spec: &OperatorSpec) -> Result<()> {
        spec.validate().map_err(|msg| anyhow!(msg))?;
        let body = serde_json::to_string(spec)?;
        busy::run_tx(&self.conn, "BEGIN IMMEDIATE", || async {
            let existing = read_operator(&self.conn, &spec.id).await?;
            if let Some(prev) = existing {
                if prev.node_id != spec.node_id {
                    bail!("operator node ownership is immutable: {}", spec.id);
                }
                if prev.role != spec.role {
                    bail!("operator role is immutable: {}", spec.id);
                }
            }
            for peer in list_all_operators(&self.conn).await? {
                if peer.id == spec.id || peer.node_id != spec.node_id {
                    continue;
                }
                if peer.name == spec.name {
                    bail!(
                        "operator name '{}' already exists on node {}",
                        spec.name,
                        spec.node_id
                    );
                }
                if peer.linux_username == spec.linux_username {
                    bail!(
                        "linux_username '{}' already bound on node {}",
                        spec.linux_username,
                        spec.node_id
                    );
                }
            }
            self.conn
                .execute_cached(
                    "INSERT INTO fleet_definitions (kind, id, body) VALUES (?1, ?2, ?3)
                     ON CONFLICT(kind, id) DO UPDATE SET body=excluded.body",
                    params![KIND_NODE_OPERATOR, spec.id.clone(), body.clone()],
                )
                .await
                .context("upsert node_operator definition")?;
            Ok(())
        })
        .await
    }

    pub async fn get_operator(&self, id: &str) -> Result<Option<OperatorSpec>> {
        read_operator(&self.conn, id).await
    }

    pub async fn get_operator_by_name(
        &self,
        node_id: &str,
        name: &str,
    ) -> Result<Option<OperatorSpec>> {
        Ok(list_all_operators(&self.conn)
            .await?
            .into_iter()
            .find(|op| op.node_id == node_id && op.name == name))
    }

    pub async fn list_operators(&self, node_id: Option<&str>) -> Result<Vec<OperatorSpec>> {
        let mut ops: Vec<OperatorSpec> = list_all_operators(&self.conn)
            .await?
            .into_iter()
            .filter(|op| node_id.is_none_or(|n| op.node_id == n))
            .collect();
        sort_operators(&mut ops);
        Ok(ops)
    }

    pub async fn delete_operator(&self, id: &str) -> Result<bool> {
        busy::run_tx(&self.conn, "BEGIN IMMEDIATE", || async {
            if let Some(existing) = read_operator(&self.conn, id).await? {
                if existing.role == OperatorRole::Root {
                    bail!("cannot delete built-in root operator: {id}");
                }
            }
            let affected = self
                .conn
                .execute_cached(
                    "DELETE FROM fleet_definitions WHERE kind=?1 AND id=?2",
                    params![KIND_NODE_OPERATOR, id],
                )
                .await
                .context("delete node_operator definition")?;
            Ok(affected > 0)
        })
        .await
    }

    pub async fn bind_execution_operator(
        &self,
        execution_id: &str,
        operator_id: &str,
        node_id: &str,
        created_at: i64,
    ) -> Result<()> {
        let body = serde_json::to_string(&ExecutionOperatorBinding {
            operator_id: operator_id.to_owned(),
            node_id: node_id.to_owned(),
            created_at,
        })?;
        busy::run_tx(&self.conn, "BEGIN IMMEDIATE", || async {
            self.conn
                .execute_cached(
                    "INSERT OR IGNORE INTO fleet_definitions (kind, id, body) VALUES (?1, ?2, ?3)",
                    params![KIND_EXECUTION_OPERATOR, execution_id, body.clone()],
                )
                .await
                .context("bind execution_operator definition")?;
            Ok(())
        })
        .await
    }

    pub async fn execution_operator(&self, execution_id: &str) -> Result<Option<String>> {
        let mut rows = self
            .conn
            .query_cached(
                "SELECT body FROM fleet_definitions WHERE kind=?1 AND id=?2",
                params![KIND_EXECUTION_OPERATOR, execution_id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => {
                let b: ExecutionOperatorBinding = serde_json::from_str(&row.get::<String>(0)?)
                    .context("decode execution_operator binding")?;
                Ok(Some(b.operator_id))
            }
            None => Ok(None),
        }
    }

    pub async fn execution_operators_map(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let mut out = HashMap::new();
        if ids.is_empty() {
            return Ok(out);
        }
        const CHUNK: usize = 250;
        for chunk in ids.chunks(CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT id, body FROM fleet_definitions WHERE kind = ? AND id IN ({placeholders})"
            );
            let mut vals: Vec<turso::Value> = Vec::with_capacity(chunk.len() + 1);
            vals.push(KIND_EXECUTION_OPERATOR.into());
            vals.extend(chunk.iter().cloned().map(turso::Value::from));
            let mut rows = self.conn.query(&sql, turso::params_from_iter(vals)).await?;
            while let Some(row) = rows.next().await? {
                let id: String = row.get(0)?;
                let b: ExecutionOperatorBinding = serde_json::from_str(&row.get::<String>(1)?)
                    .context("decode execution_operator binding")?;
                out.insert(id, b.operator_id);
            }
        }
        Ok(out)
    }

    pub async fn indexes_by_operator(
        &self,
        operator_id: &str,
        kind: Option<ExecutionKind>,
        limit: u32,
    ) -> Result<Vec<ExecutionIndex>> {
        let cap = limit.clamp(1, 10000) as usize;
        let mut rows = self
            .conn
            .query_cached(
                "SELECT e.id, e.created_at, e.kind, e.node_id, e.status, d.body
                 FROM execution_index e
                 LEFT JOIN fleet_definitions d
                   ON d.kind=?1 AND d.id=e.id
                 WHERE (?2 IS NULL OR e.kind=?2)
                 ORDER BY e.created_at DESC, e.id ASC",
                params![KIND_EXECUTION_OPERATOR, kind.map(|v| v.prefix().to_owned()),],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            let body: Option<String> = row.get(5)?;
            let matches = match body {
                Some(raw) => {
                    let binding: ExecutionOperatorBinding =
                        serde_json::from_str(&raw).context("decode execution_operator binding")?;
                    binding.operator_id == operator_id
                }
                None => {
                    // Legacy pre-upgrade sessions had no operator_id binding and executed as
                    // their owning node's root Operator; keep them visible & deletable under root.
                    let node_id: String = row.get(3)?;
                    root_operator_id(&node_id) == operator_id
                }
            };
            if matches {
                out.push(decode_index(row)?);
                if out.len() >= cap {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub async fn count_active_executions_for_operator(&self, operator_id: &str) -> Result<u64> {
        let mut rows = self
            .conn
            .query_cached(
                "SELECT d.body
                 FROM execution_index e
                 INNER JOIN fleet_definitions d
                   ON d.kind=?1 AND d.id=e.id
                 WHERE e.status IN ('pending','running','cancelling')",
                [KIND_EXECUTION_OPERATOR],
            )
            .await?;
        let mut count = 0u64;
        while let Some(row) = rows.next().await? {
            let body: String = row.get(0)?;
            let binding: ExecutionOperatorBinding =
                serde_json::from_str(&body).context("decode execution_operator binding")?;
            if binding.operator_id == operator_id {
                count += 1;
            }
        }
        Ok(count)
    }
}

#[path = "access/operators.rs"]
mod database_access;
