use super::super::{FleetConnection, FleetStore};
use anyhow::{ensure, Context, Result};
use opencoder_database::busy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turso::params;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeRecord {
    pub id: String,
    pub release_id: String,
    pub config: Value,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeOwner {
    pub execution_id: String,
    pub runtime_id: String,
    pub release_id: String,
}

impl FleetConnection {
    pub async fn register_runtime(&self, runtime: &RuntimeRecord) -> Result<()> {
        ensure!(
            opencoder_core::fleet::valid_id(&runtime.id),
            "invalid runtime id"
        );
        ensure!(
            opencoder_core::fleet::valid_id(&runtime.release_id),
            "invalid release id"
        );
        ensure!(runtime.mode == "staged", "runtime must register staged");
        let config = serde_json::to_string(&runtime.config)?;
        busy::run_tx(&self.conn, "BEGIN IMMEDIATE", || async {
            self.conn
                .execute_cached(
                    "INSERT INTO host_runtimes VALUES (?1,?2,?3,'staged') ON CONFLICT(id) DO NOTHING",
                    params![
                        runtime.id.clone(),
                        runtime.release_id.clone(),
                        config.clone()
                    ],
                )
                .await?;
            Ok(())
        })
        .await?;
        let mut rows = self
            .conn
            .query_cached(
                "SELECT release_id,config FROM host_runtimes WHERE id=?1",
                [runtime.id.as_str()],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            anyhow::bail!("runtime identity disappeared during registration check");
        };
        ensure!(
            row.get::<String>(0)? == runtime.release_id && row.get::<String>(1)? == config,
            "runtime identity already registered with different configuration"
        );
        Ok(())
    }

    pub async fn runtimes(&self) -> Result<Vec<RuntimeRecord>> {
        let mut rows = self
            .conn
            .query_cached(
                "SELECT id,release_id,config,mode FROM host_runtimes ORDER BY id",
                (),
            )
            .await?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().await? {
            records.push(RuntimeRecord {
                id: row.get(0)?,
                release_id: row.get(1)?,
                config: serde_json::from_str(&row.get::<String>(2)?)?,
                mode: row.get(3)?,
            });
        }
        Ok(records)
    }

    /// Activation affects only previously unseen IDs. Ownership never moves.
    pub async fn activate_runtime(&self, id: &str) -> Result<()> {
        let tx = busy::immediate_with_retry(&self.conn).await?;
        let mut rows =
            opencoder_database::query_cached(&tx, "SELECT 1 FROM host_runtimes WHERE id=?1", [id])
                .await?;
        ensure!(
            rows.next().await?.is_some(),
            "candidate runtime is not registered"
        );
        drop(rows);
        opencoder_database::execute_cached(
            &tx,
            "UPDATE host_runtimes SET mode='retired' WHERE mode='active' AND id!=?1",
            [id],
        )
        .await?;
        opencoder_database::execute_cached(
            &tx,
            "UPDATE host_runtimes SET mode='active' WHERE id=?1",
            [id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn owner(&self, execution_id: &str) -> Result<Option<RuntimeOwner>> {
        let mut rows = self.conn.query_cached("SELECT o.runtime_id,r.release_id FROM runtime_owners o JOIN host_runtimes r ON r.id=o.runtime_id WHERE o.execution_id=?1", [execution_id]).await?;
        rows.next()
            .await?
            .map(|row| {
                Ok(RuntimeOwner {
                    execution_id: execution_id.into(),
                    runtime_id: row.get(0)?,
                    release_id: row.get(1)?,
                })
            })
            .transpose()
    }

    /// First acceptance and activation serialize in SQLite. Children explicitly
    /// inherit the reporting runtime; an existing row is never overwritten.
    pub async fn assign_runtime(
        &self,
        execution_id: &str,
        inherited: Option<&str>,
    ) -> Result<String> {
        // Ownership is immutable. Inventory and history reads must not take
        // the shared database's writer lock for every already-known task.
        if let Some(owner) = self.owner(execution_id).await? {
            ensure!(
                inherited.is_none_or(|id| id == owner.runtime_id),
                "execution runtime ownership conflict"
            );
            return Ok(owner.runtime_id);
        }
        let tx = busy::immediate_with_retry(&self.conn).await?;
        let mut rows = opencoder_database::query_cached(
            &tx,
            "SELECT runtime_id FROM runtime_owners WHERE execution_id=?1",
            [execution_id],
        )
        .await?;
        if let Some(row) = rows.next().await? {
            let runtime: String = row.get(0)?;
            ensure!(
                inherited.is_none_or(|id| id == runtime),
                "execution runtime ownership conflict"
            );
            return Ok(runtime);
        }
        drop(rows);
        let mut rows = match inherited {
            Some(id) => {
                opencoder_database::query_cached(
                    &tx,
                    "SELECT id FROM host_runtimes WHERE id=?1",
                    [id],
                )
                .await?
            }
            None => {
                opencoder_database::query_cached(
                    &tx,
                    "SELECT id FROM host_runtimes WHERE mode='active'",
                    (),
                )
                .await?
            }
        };
        let runtime: String = rows.next().await?.context("no active runtime")?.get(0)?;
        drop(rows);
        opencoder_database::execute_cached(
            &tx,
            "INSERT INTO runtime_owners VALUES (?1,?2)",
            params![execution_id, runtime.clone()],
        )
        .await?;
        tx.commit().await?;
        Ok(runtime)
    }
}

#[path = "access/runtimes.rs"]
mod database_access;
