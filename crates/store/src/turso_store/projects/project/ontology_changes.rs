//! Turso persistence for Project/Initiative Ontology change links.

use crate::project::ontology_changes::{
    normalize_note, validate_batch, NewOntologyChange, OntologyChangeAction, OntologyChangeError,
    OntologyChangeScope, OntologyTargetKind, ProjectOntologyChange, ProjectOntologySkip,
};
use anyhow::{Context, Result};
use std::collections::HashSet;
use turso::{params, Connection};

const COLS: &str = "id, scope_type, scope_id, env_key, target_kind, target_id, action, note, recorded_revision, recorded_by, created_at, updated_at";
const SKIP_COLS: &str = "scope_type, scope_id, note, skipped_by, updated_at";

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
    conn.execute(
        "CREATE TABLE IF NOT EXISTS project_ontology_skips (
            scope_type TEXT NOT NULL CHECK(scope_type IN ('project','initiative')),
            scope_id TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            skipped_by TEXT,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY(scope_type, scope_id)
        )",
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
        conn.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS project_ontology_skips_delete_{scope}
                 AFTER DELETE ON {table} BEGIN
                 DELETE FROM project_ontology_skips WHERE scope_type='{scope}' AND scope_id=OLD.id;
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
                    opencoder_database::execute_cached(
                        conn,
                        "DELETE FROM project_ontology_changes WHERE id = ?1",
                        params![item.id.as_str()],
                    )
                    .await?;
                }
            }
        }
        if !normalized.is_empty() {
            opencoder_database::execute_cached(
                conn,
                "DELETE FROM project_ontology_skips WHERE scope_type = ?1 AND scope_id = ?2",
                params![scope.as_str(), scope_id],
            )
            .await?;
            if scope == OntologyChangeScope::Initiative {
                opencoder_database::execute_cached(
                    conn,
                    "DELETE FROM project_ontology_skips
                     WHERE scope_type = 'project'
                       AND scope_id = (SELECT goal_id FROM project_initiatives WHERE id = ?1)",
                    params![scope_id],
                )
                .await?;
            }
        }
        for entry in &normalized {
            let new_id = format!("poc-{}", ulid::Ulid::new());
            opencoder_database::execute_cached(
                conn,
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
        let affected = opencoder_database::execute_cached(
            conn,
            "DELETE FROM project_ontology_changes
                 WHERE scope_type = ?1 AND scope_id = ?2 AND id = ?3",
            params![scope.as_str(), scope_id, change_id],
        )
        .await?;
        Ok(affected > 0)
    })
    .await
}

fn row_to_skip(row: &turso::Row) -> Result<ProjectOntologySkip> {
    let scope_raw: String = row.get(0)?;
    Ok(ProjectOntologySkip {
        scope_type: OntologyChangeScope::parse(&scope_raw)
            .with_context(|| format!("invalid project_ontology_skips.scope_type: {scope_raw}"))?,
        scope_id: row.get(1)?,
        note: row.get(2)?,
        skipped_by: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

pub(super) async fn list_skips(
    conn: &Connection,
    scope: Option<(OntologyChangeScope, &str)>,
) -> Result<Vec<ProjectOntologySkip>> {
    let mut rows = match scope {
        Some((scope_type, scope_id)) => {
            conn.query(
                &format!(
                    "SELECT {SKIP_COLS} FROM project_ontology_skips
                     WHERE scope_type = ?1 AND scope_id = ?2"
                ),
                params![scope_type.as_str(), scope_id],
            )
            .await?
        }
        None => {
            conn.query(
                &format!(
                    "SELECT {SKIP_COLS} FROM project_ontology_skips
                     ORDER BY scope_type, scope_id"
                ),
                (),
            )
            .await?
        }
    };
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row_to_skip(&row)?);
    }
    Ok(out)
}

async fn has_recorded_changes(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
) -> Result<bool> {
    let mut rows = opencoder_database::query_cached(
        conn,
        "SELECT 1 FROM project_ontology_changes
             WHERE scope_type = ?1 AND scope_id = ?2 LIMIT 1",
        params![scope.as_str(), scope_id],
    )
    .await?;
    if rows.next().await?.is_some() {
        return Ok(true);
    }
    drop(rows);
    if scope == OntologyChangeScope::Project {
        let mut child_rows = opencoder_database::query_cached(
            conn,
            "SELECT 1 FROM project_ontology_changes
                 WHERE scope_type = 'initiative'
                   AND scope_id IN (SELECT id FROM project_initiatives WHERE goal_id = ?1)
                 LIMIT 1",
            params![scope_id],
        )
        .await?;
        return Ok(child_rows.next().await?.is_some());
    }
    Ok(false)
}

pub(super) async fn set_skip(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
    skipped: bool,
    note: &str,
    actor: Option<&str>,
    now_ms: i64,
) -> Result<Option<bool>> {
    let clean_note = normalize_note(note)?;
    let clean_actor = actor.map(str::trim).filter(|s| !s.is_empty());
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
        if skipped {
            if has_recorded_changes(conn, scope, scope_id).await? {
                return Err(OntologyChangeError::Conflict(
                    "cannot mark skipped while ontology changes are recorded; remove changes first"
                        .into(),
                )
                .into());
            }
            opencoder_database::execute_cached(conn,
                "INSERT INTO project_ontology_skips (scope_type, scope_id, note, skipped_by, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(scope_type, scope_id) DO UPDATE SET
                    note = excluded.note,
                    skipped_by = excluded.skipped_by,
                    updated_at = excluded.updated_at",
                params![
                    scope.as_str(),
                    scope_id,
                    clean_note.as_str(),
                    clean_actor,
                    now_ms,
                ],
            )
            .await?;
        } else {
            opencoder_database::execute_cached(conn,
                "DELETE FROM project_ontology_skips WHERE scope_type = ?1 AND scope_id = ?2",
                params![scope.as_str(), scope_id],
            )
            .await?;
        }
        Ok(Some(skipped))
    })
    .await
}

pub(super) async fn remove_scope(
    conn: &Connection,
    scope: OntologyChangeScope,
    scope_id: &str,
) -> Result<()> {
    opencoder_database::execute_cached(
        conn,
        "DELETE FROM project_ontology_changes WHERE scope_type = ?1 AND scope_id = ?2",
        params![scope.as_str(), scope_id],
    )
    .await?;
    opencoder_database::execute_cached(
        conn,
        "DELETE FROM project_ontology_skips WHERE scope_type = ?1 AND scope_id = ?2",
        params![scope.as_str(), scope_id],
    )
    .await?;
    Ok(())
}
