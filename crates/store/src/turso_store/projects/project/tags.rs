//! Transactional tag catalog and TODO selection changes.
use crate::project::{
    tags::{
        reconcile_links_projected, reconcile_single_todo_existing, reconcile_single_todo_selection,
        TagError,
    },
    ProjectTag, ProjectTodoTag,
};
use crate::{ProjectTodoPatch, ProjectTodoRecord};
use anyhow::Result;
use opencoder_database::{execute_cached, query_cached};
use std::collections::HashSet;
use turso::{params, Connection};

pub(super) async fn list(conn: &Connection) -> Result<Vec<ProjectTag>> {
    let mut rows = query_cached(
        conn,
        "SELECT id,scope_type,scope_id,name FROM project_tags ORDER BY name,id",
        (),
    )
    .await?;
    let mut result = vec![];
    while let Some(row) = rows.next().await? {
        result.push(ProjectTag {
            id: row.get(0)?,
            scope_type: row.get(1)?,
            scope_id: row.get(2)?,
            name: row.get(3)?,
        });
    }
    Ok(result)
}

pub(super) async fn links(conn: &Connection) -> Result<Vec<ProjectTodoTag>> {
    let mut rows = query_cached(
        conn,
        "SELECT todo_id,tag_id FROM project_todo_tags ORDER BY todo_id,tag_id",
        (),
    )
    .await?;
    let mut result = vec![];
    while let Some(row) = rows.next().await? {
        result.push(ProjectTodoTag {
            todo_id: row.get(0)?,
            tag_id: row.get(1)?,
        });
    }
    Ok(result)
}

pub(super) async fn links_for_todo(conn: &Connection, todo_id: &str) -> Result<Vec<String>> {
    let mut rows = query_cached(
        conn,
        "SELECT tag_id FROM project_todo_tags WHERE todo_id = ?1 ORDER BY tag_id",
        params![todo_id],
    )
    .await?;
    let mut result = vec![];
    while let Some(row) = rows.next().await? {
        result.push(row.get(0)?);
    }
    Ok(result)
}

async fn lookup_initiative_scope(
    conn: &Connection,
    raw_initiative_id: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    let Some(iid) = raw_initiative_id else {
        return Ok((None, None));
    };
    let mut rows = query_cached(
        conn,
        "SELECT goal_id FROM project_initiatives WHERE id = ?1",
        params![iid],
    )
    .await?;
    match rows.next().await? {
        Some(row) => Ok((Some(iid.to_owned()), row.get(0)?)),
        None => Ok((None, None)),
    }
}

async fn apply_single_todo_diff(
    conn: &Connection,
    todo_id: &str,
    current: &[String],
    desired: &[String],
) -> Result<()> {
    let desired_set: HashSet<&str> = desired.iter().map(String::as_str).collect();
    let current_set: HashSet<&str> = current.iter().map(String::as_str).collect();
    for tag_id in current {
        if !desired_set.contains(tag_id.as_str()) {
            execute_cached(
                conn,
                "DELETE FROM project_todo_tags WHERE todo_id=?1 AND tag_id=?2",
                params![todo_id, tag_id.as_str()],
            )
            .await?;
        }
    }
    for tag_id in desired {
        if !current_set.contains(tag_id.as_str()) {
            execute_cached(
                conn,
                "INSERT INTO project_todo_tags(todo_id,tag_id) VALUES (?1,?2)",
                params![todo_id, tag_id.as_str()],
            )
            .await?;
        }
    }
    Ok(())
}

/// O(1) single-TODO tag reconciliation: avoids loading full `project_todos`,
/// `project_initiatives`, or `project_todo_tags` tables.
async fn reconcile_single_todo(
    conn: &Connection,
    todo_id: &str,
    selection: Option<&[String]>,
    known_initiative_id: Option<Option<&str>>,
) -> Result<()> {
    let raw_initiative_id = match known_initiative_id {
        Some(opt) => opt.map(str::to_owned),
        None => {
            let mut rows = query_cached(
                conn,
                "SELECT initiative_id FROM project_todos WHERE id = ?1",
                params![todo_id],
            )
            .await?;
            let Some(row) = rows.next().await? else {
                anyhow::bail!(TagError::InvalidScope);
            };
            row.get(0)?
        }
    };
    let current = links_for_todo(conn, todo_id).await?;
    if selection.is_some_and(|ids| ids.is_empty()) && current.is_empty() {
        return Ok(());
    }
    let tags = list(conn).await?;
    let (init_id, goal_id) = lookup_initiative_scope(conn, raw_initiative_id.as_deref()).await?;
    let desired = match selection {
        Some(ids) => {
            reconcile_single_todo_selection(&tags, init_id.as_deref(), goal_id.as_deref(), ids)?
        }
        None => {
            reconcile_single_todo_existing(&tags, init_id.as_deref(), goal_id.as_deref(), &current)
        }
    };
    apply_single_todo_diff(conn, todo_id, &current, &desired).await
}

async fn initiative_projections(conn: &Connection) -> Result<Vec<(String, Option<String>)>> {
    let mut rows = query_cached(conn, "SELECT id, goal_id FROM project_initiatives", ()).await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push((row.get(0)?, row.get(1)?));
    }
    Ok(out)
}

async fn todo_projections(conn: &Connection) -> Result<Vec<(String, Option<String>)>> {
    let mut rows = query_cached(conn, "SELECT id, initiative_id FROM project_todos", ()).await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push((row.get(0)?, row.get(1)?));
    }
    Ok(out)
}

pub(super) async fn reconcile(
    conn: &Connection,
    previous: &[ProjectTag],
    selection: Option<(&str, &[String])>,
) -> Result<()> {
    if previous.is_empty() {
        if let Some((todo_id, ids)) = selection {
            return reconcile_single_todo(conn, todo_id, Some(ids), None).await;
        }
    }
    let tags = list(conn).await?;
    let initiatives = initiative_projections(conn).await?;
    let todos = todo_projections(conn).await?;
    let current = links(conn).await?;
    let mut old_links = current.clone();
    if let Some((todo_id, ids)) = selection {
        let todo = todos
            .iter()
            .find(|(id, _)| id == todo_id)
            .ok_or(TagError::InvalidScope)?;
        let (init_id, goal_id) = lookup_initiative_scope(conn, todo.1.as_deref()).await?;
        let canonical =
            reconcile_single_todo_selection(&tags, init_id.as_deref(), goal_id.as_deref(), ids)?;
        old_links.retain(|link| link.todo_id != todo_id);
        old_links.extend(canonical.into_iter().map(|tag_id| ProjectTodoTag {
            todo_id: todo_id.into(),
            tag_id,
        }));
    }
    let init_refs: Vec<(&str, Option<&str>)> = initiatives
        .iter()
        .map(|(id, g)| (id.as_str(), g.as_deref()))
        .collect();
    let todo_refs: Vec<(&str, Option<&str>)> = todos
        .iter()
        .map(|(id, i)| (id.as_str(), i.as_deref()))
        .collect();
    let desired = reconcile_links_projected(previous, &tags, &init_refs, &todo_refs, &old_links);
    let desired_set: HashSet<(&str, &str)> = desired
        .iter()
        .map(|l| (l.todo_id.as_str(), l.tag_id.as_str()))
        .collect();
    let current_set: HashSet<(&str, &str)> = current
        .iter()
        .map(|l| (l.todo_id.as_str(), l.tag_id.as_str()))
        .collect();
    for link in &current {
        if !desired_set.contains(&(link.todo_id.as_str(), link.tag_id.as_str())) {
            execute_cached(
                conn,
                "DELETE FROM project_todo_tags WHERE todo_id=?1 AND tag_id=?2",
                params![link.todo_id.as_str(), link.tag_id.as_str()],
            )
            .await?;
        }
    }
    for link in &desired {
        if !current_set.contains(&(link.todo_id.as_str(), link.tag_id.as_str())) {
            execute_cached(
                conn,
                "INSERT INTO project_todo_tags(todo_id,tag_id) VALUES (?1,?2)",
                params![link.todo_id.as_str(), link.tag_id.as_str()],
            )
            .await?;
        }
    }
    Ok(())
}

pub(super) async fn write(conn: &Connection, tag: &ProjectTag) -> Result<()> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        let previous = list(conn).await?;
        let table = match tag.scope_type.as_str() {
            "global" if tag.scope_id.is_empty() => None,
            "project" => Some("project_goals"),
            "initiative" => Some("project_initiatives"),
            _ => anyhow::bail!(TagError::InvalidScope),
        };
        if let Some(table) = table {
            let mut owner = conn
                .query(
                    &format!("SELECT id FROM {table} WHERE id=?"),
                    params![tag.scope_id.as_str()],
                )
                .await?;
            anyhow::ensure!(owner.next().await?.is_some(), TagError::InvalidScope);
        }
        anyhow::ensure!(
            !previous.iter().any(|t| t.id != tag.id
                && t.scope_type == tag.scope_type
                && t.scope_id == tag.scope_id
                && t.name == tag.name),
            TagError::Duplicate
        );
        if previous.iter().any(|t| t.id == tag.id) {
            execute_cached(
                conn,
                "UPDATE project_tags SET name=?1,scope_type=?2,scope_id=?3 WHERE id=?4",
                params![
                    tag.name.as_str(),
                    tag.scope_type.as_str(),
                    tag.scope_id.as_str(),
                    tag.id.as_str()
                ],
            )
            .await?;
        } else {
            execute_cached(
                conn,
                "INSERT INTO project_tags(id,scope_type,scope_id,name) VALUES (?1,?2,?3,?4)",
                params![
                    tag.id.as_str(),
                    tag.scope_type.as_str(),
                    tag.scope_id.as_str(),
                    tag.name.as_str()
                ],
            )
            .await?;
        }
        reconcile(conn, &previous, None).await
    })
    .await
}

pub(super) async fn delete(conn: &Connection, id: &str) -> Result<bool> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        let previous = list(conn).await?;
        let changed =
            execute_cached(conn, "DELETE FROM project_tags WHERE id=?1", params![id]).await? > 0;
        reconcile(conn, &previous, None).await?;
        Ok(changed)
    })
    .await
}

pub(super) async fn create_todo(
    conn: &Connection,
    todo: &ProjectTodoRecord,
    ids: &[String],
) -> Result<()> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        super::super::project_runs::create_todo(conn, todo).await?;
        if ids.is_empty() {
            return Ok(());
        }
        reconcile_single_todo(
            conn,
            &todo.id,
            Some(ids),
            Some(todo.initiative_id.as_deref()),
        )
        .await
    })
    .await
}

pub(super) async fn patch_todo(
    conn: &Connection,
    id: &str,
    patch: &ProjectTodoPatch,
    ids: Option<&[String]>,
    expected: Option<&crate::project::acceptance::TodoAcceptance>,
    now: i64,
) -> Result<bool> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        if let Some(expected) = expected {
            anyhow::ensure!(
                expected.permits_patch(patch),
                "acceptance cannot change task requirements"
            );
            super::acceptance::check(conn, id, expected).await?;
        }
        let changed = super::super::project_runs::patch_todo(conn, id, patch, now).await?;
        if changed && (patch.initiative_id.is_some() || ids.is_some()) {
            let known_init = patch.initiative_id.as_ref().map(|opt| opt.as_deref());
            reconcile_single_todo(conn, id, ids, known_init).await?;
        }
        Ok(changed)
    })
    .await
}
