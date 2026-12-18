//! Turso persistence for Project/Initiative Ontology change links.

use crate::project::ontology_changes::{
    validate_batch, NewOntologyChange, OntologyChangeAction, OntologyChangeScope,
    OntologyTargetKind, ProjectOntologyChange,
};
use anyhow::{Context, Result};
use std::collections::HashSet;
use turso::{params, Connection};

const COLS: &str = "id, scope_type, scope_id, env_key, target_kind, target_id, action, note, recorded_revision, recorded_by, created_at, updated_at";

fn scope_table(scope: OntologyChangeScope) -> &'static str {
    match scope {
        OntologyChangeScope::Project => "project_goals",
        OntologyChangeScope::Initiative => "project_initiatives",
    }
}

pub(crate) async fn initialize(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS project_ontology_changes (
            id TEXT PRIMARY KEY,
            scope_type TEXT NOT NULL CHECK(scope_type IN ('project','initiative')),
            scope_id TEXT NOT NULL,
            env_key TEXT NOT NULL,
            target_kind TEXT NOT NULL CHECK(target_kind IN ('entity','relationship')),
            target_id TEXT NOT NULL,
            action TEXT NOT NULL CHECK(action IN ('create','update','delete')),
            note TEXT NOT NULL DEFAULT '',
            recorded_revision INTEGER,
            recorded_by TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            UNIQUE(scope_type, scope_id, env_key, target_kind, target_id)
        )",
        (),
    )
    .await?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_project_ontology_changes_scope
         ON project_ontology_changes(scope_type, scope_id)",
        (),
    )
    .await?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_project_ontology_changes_target
         ON project_ontology_changes(env_key, target_kind, target_id)",
        (),
    )
    .await?;
    for (scope, table) in [
        ("project", "project_goals"),
        ("initiative", "project_initiatives"),
    ] {
        conn.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS project_ontology_changes_delete_{scope}
                 AFTER DELETE ON {table} BEGIN
                 DELETE FROM project_ontology_changes WHERE scope_type='{scope}' AND scope_id=OLD.id;
                 END"
            ),
            (),
        )
        .await?;
    }
    Ok(())
}

fn row_to_record(row: &turso::Row) -> Result<ProjectOntologyChange> {
    let scope_raw: String = row.get(1)?;
    let kind_raw: String = row.get(4)?;
    let action_raw: String = row.get(6)?;
    Ok(ProjectOntologyChange {
        id: row.get(0)?,
        scope_type: OntologyChangeScope::parse(&scope_raw)
            .with_context(|| format!("invalid project_ontology_changes.scope_type: {scope_raw}"))?,
        scope_id: row.get(2)?,
        env_key: row.get(3)?,
        target_kind: OntologyTargetKind::parse(&kind_raw)
            .with_context(|| format!("invalid project_ontology_changes.target_kind: {kind_raw}"))?,
        target_id: row.get(5)?,
        action: OntologyChangeAction::parse(&action_raw)
            .with_context(|| format!("invalid project_ontology_changes.action: {action_raw}"))?,
        note: row.get(7)?,
        recorded_revision: row.get(8)?,
        recorded_by: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

pub(super) async fn list(
    conn: &Connection,
    scope: Option<(OntologyChangeScope, &str)>,
) -> Result<Vec<ProjectOntologyChange>> {
    let mut rows = match scope {
        Some((scope_type, scope_id)) => {
            conn.query(
                &format!(
                    "SELECT {COLS} FROM project_ontology_changes
                     WHERE scope_type = ?1 AND scope_id = ?2
                     ORDER BY env_key, target_kind, created_at, id"
                ),
                params![scope_type.as_str(), scope_id],
            )
            .await?
        }
        None => {
            conn.query(
                &format!(
                    "SELECT {COLS} FROM project_ontology_changes
                     ORDER BY scope_type, scope_id, env_key, target_kind, created_at, id"
                ),
                (),
            )
            .await?
        }
    };
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row_to_record(&row)?);
    }
    Ok(out)
}

pub(super) async fn upsert(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
    replace_env: Option<&str>,
    entries: &[NewOntologyChange],
    now_ms: i64,
) -> Result<Option<Vec<ProjectOntologyChange>>> {
    let normalized = validate_batch(entries, replace_env.is_some())?;
    let replace_env = match replace_env {
        Some(raw) => Some(crate::project::ontology_changes::normalize_env_key(Some(
            raw,
        ))?),
        None => None,
    };
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        if !super::exists(
            conn,
            &format!("SELECT 1 FROM {} WHERE id = ?1", scope_table(scope)),
            scope_id,
        )
        .await?
        {
            return Ok(None);
        }
        if let Some(ref env_key) = replace_env {
            let keep: HashSet<(OntologyTargetKind, &str)> = normalized
                .iter()
                .filter(|item| item.env_key == *env_key)
                .map(|item| (item.target_kind, item.target_id.as_str()))
                .collect();
            let existing = list(conn, Some((scope, scope_id))).await?;
            for item in existing {
                if item.env_key == *env_key
                    && !keep.contains(&(item.target_kind, item.target_id.as_str()))
                {
                    conn.execute(
                        "DELETE FROM project_ontology_changes WHERE id = ?1",
                        params![item.id.as_str()],
                    )
                    .await?;
                }
            }
        }
        for entry in &normalized {
            let new_id = format!("poc-{}", ulid::Ulid::new());
            conn.execute(
                "INSERT INTO project_ontology_changes (
                    id, scope_type, scope_id, env_key, target_kind, target_id,
                    action, note, recorded_revision, recorded_by, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(scope_type, scope_id, env_key, target_kind, target_id) DO UPDATE SET
                    action = excluded.action,
                    note = excluded.note,
                    recorded_revision = excluded.recorded_revision,
                    recorded_by = excluded.recorded_by,
                    updated_at = excluded.updated_at",
                params![
                    new_id.as_str(),
                    scope.as_str(),
                    scope_id,
                    entry.env_key.as_str(),
                    entry.target_kind.as_str(),
                    entry.target_id.as_str(),
                    entry.action.as_str(),
                    entry.note.as_str(),
                    entry.recorded_revision,
                    entry.recorded_by.as_deref(),
                    now_ms,
                    now_ms,
                ],
            )
            .await?;
        }
        Ok(Some(list(conn, Some((scope, scope_id))).await?))
    })
    .await
}

pub(super) async fn delete(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
    change_id: &str,
) -> Result<bool> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        let affected = conn
            .execute(
                "DELETE FROM project_ontology_changes
                 WHERE scope_type = ?1 AND scope_id = ?2 AND id = ?3",
                params![scope.as_str(), scope_id, change_id],
            )
            .await?;
        Ok(affected > 0)
    })
    .await
}

pub(super) async fn remove_scope(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
) -> Result<()> {
    conn.execute(
        "DELETE FROM project_ontology_changes WHERE scope_type = ?1 AND scope_id = ?2",
        params![scope.as_str(), scope_id],
    )
    .await?;
    Ok(())
}
