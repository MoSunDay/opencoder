use anyhow::{Context, Result};
use turso::{params, Connection};

use crate::types::{SubagentStatus, SubagentTaskRecord};

const INSERT: &str = "\
INSERT INTO subagent_tasks \
  (task_id, parent_session_id, child_session_id, parent_message_id, agent, prompt, name, result, status, ok, started_at, completed_at) \
VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, NULL, ?, NULL)";

const COMPLETE: &str = "\
UPDATE subagent_tasks SET result = ?1, ok = ?2, status = ?3, completed_at = ?4 \
WHERE parent_session_id = ?5 AND task_id = ?6 AND status IN ('running', 'cancelled')";

const SELECT_BY_PARENT: &str = "\
SELECT task_id, parent_session_id, child_session_id, parent_message_id, agent, prompt, result, status, ok, started_at, completed_at, name \
FROM subagent_tasks WHERE parent_session_id = ?1 ORDER BY seq ASC";

/// Metadata-only list: `result` is a NULL literal, so the bulky text is never
/// read from the table (the shared row mapping yields `result: None`).
const SELECT_META_BY_PARENT: &str = "\
SELECT task_id, parent_session_id, child_session_id, parent_message_id, agent, prompt, NULL, status, ok, started_at, completed_at, name \
FROM subagent_tasks WHERE parent_session_id = ?1 ORDER BY seq ASC";

/// The identity pair `(parent_session_id, task_id)`: the unique index
/// `idx_subagent_tasks_parent_task` guarantees at most one row.
const SELECT_BY_PAIR: &str = "\
SELECT task_id, parent_session_id, child_session_id, parent_message_id, agent, prompt, result, status, ok, started_at, completed_at, name \
FROM subagent_tasks WHERE parent_session_id = ?1 AND task_id = ?2 LIMIT 1";

/// Id-first lookup (`--session <task_id>`): the id is a provider tool_call id
/// that another parent may have reused, so order by the monotonic `seq` to
/// keep the row deterministic (the most recently inserted wins).
const SELECT_BY_TASK_ID: &str = "\
SELECT task_id, parent_session_id, child_session_id, parent_message_id, agent, prompt, result, status, ok, started_at, completed_at, name \
FROM subagent_tasks WHERE task_id = ?1 ORDER BY seq DESC LIMIT 1";

const CANCEL: &str = "UPDATE subagent_tasks SET status = ?1, completed_at = ?2 WHERE parent_session_id = ?3 AND task_id = ?4";

/// Map one row to a record. Column layout shared by every SELECT above:
/// task_id, parent_session_id, child_session_id, parent_message_id, agent,
/// prompt, result, status, ok, started_at, completed_at, name (`result` is
/// whatever the query selected: the stored text, or NULL for the
/// metadata-only list).
fn row_to_record(row: &turso::Row) -> Result<SubagentTaskRecord> {
    let status_str: String = row.get(7)?;
    Ok(SubagentTaskRecord {
        task_id: row.get(0)?,
        parent_session_id: row.get(1)?,
        child_session_id: row.get(2)?,
        parent_message_id: row.get(3)?,
        agent: row.get(4)?,
        prompt: row.get(5)?,
        result: row.get(6)?,
        status: SubagentStatus::parse(&status_str),
        ok: row.get::<Option<i64>>(8)?.map(|v| v != 0),
        started_at: row.get(9)?,
        completed_at: row.get(10)?,
        name: row.get(11)?,
    })
}

pub async fn create(conn: &Connection, rec: &SubagentTaskRecord) -> Result<()> {
    let parent_msg: Option<&str> = rec.parent_message_id.as_deref();
    super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(
            conn,
            INSERT,
            params![
                rec.task_id.as_str(),
                rec.parent_session_id.as_str(),
                rec.child_session_id.as_str(),
                parent_msg,
                rec.agent.as_str(),
                rec.prompt.as_str(),
                rec.name.as_deref(),
                rec.status.as_str(),
                rec.started_at,
            ],
        )
        .await?;
        Ok(())
    })
    .await
    .context("insert subagent_task")
}

/// Complete the task `(parent_session_id, task_id)`. The parent is part of
/// the write's identity: `task_id` is the provider's tool_call id, which a
/// different session may reuse, so a write keyed by the id alone could
/// clobber another session's row. Terminal states stay terminal (the status
/// guard); a missing pair (0 rows) is an error, never a silent no-op.
pub async fn complete(
    conn: &Connection,
    parent_session_id: &str,
    task_id: &str,
    result: &str,
    ok: bool,
) -> Result<()> {
    let status = if ok {
        SubagentStatus::Completed
    } else {
        SubagentStatus::Failed
    };
    let now = opencoder_core::message::now_ms();
    let rows = super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(
            conn,
            COMPLETE,
            params![result, ok, status.as_str(), now, parent_session_id, task_id],
        )
        .await
        .context("update subagent_task completion")
    })
    .await?;
    if rows == 0 {
        anyhow::bail!("subagent_task not found: {parent_session_id}/{task_id}");
    }
    Ok(())
}

/// Cancel the task `(parent_session_id, task_id)` -- same identity and
/// missing-pair error as [`complete`]. No status guard on purpose: the
/// timeout handler cancels AFTER the child's cleanup may have completed the
/// row (terminal -> Cancelled is a legitimate override).
pub async fn cancel(conn: &Connection, parent_session_id: &str, task_id: &str) -> Result<()> {
    let now = opencoder_core::message::now_ms();
    let rows = super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(
            conn,
            CANCEL,
            params![
                SubagentStatus::Cancelled.as_str(),
                now,
                parent_session_id,
                task_id
            ],
        )
        .await
        .context("cancel subagent_task")
    })
    .await?;
    if rows == 0 {
        anyhow::bail!("subagent_task not found: {parent_session_id}/{task_id}");
    }
    Ok(())
}

async fn rows_for(
    conn: &Connection,
    sql: &str,
    parent_session_id: &str,
) -> Result<Vec<SubagentTaskRecord>> {
    let mut stmt = conn
        .prepare_cached(sql)
        .await
        .context("prepare subagent_tasks select")?;
    let mut rows = stmt
        .query(params![parent_session_id])
        .await
        .context("query subagent_tasks")?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row_to_record(&row)?);
    }
    Ok(out)
}

/// Every task of one parent in insertion (`seq`) order, results included.
pub async fn list(conn: &Connection, parent_session_id: &str) -> Result<Vec<SubagentTaskRecord>> {
    rows_for(conn, SELECT_BY_PARENT, parent_session_id).await
}

/// Same rows and order as [`list`], but `result` is never read from the
/// table: every record carries `result: None` (metadata-only consumers).
pub async fn list_meta(
    conn: &Connection,
    parent_session_id: &str,
) -> Result<Vec<SubagentTaskRecord>> {
    rows_for(conn, SELECT_META_BY_PARENT, parent_session_id).await
}

async fn one_for(
    conn: &Connection,
    sql: &str,
    binds: impl turso::IntoParams,
) -> Result<Option<SubagentTaskRecord>> {
    let mut stmt = conn
        .prepare_cached(sql)
        .await
        .context("prepare subagent_tasks select")?;
    let mut rows = stmt.query(binds).await.context("query subagent_tasks")?;
    match rows.next().await? {
        Some(row) => Ok(Some(row_to_record(&row)?)),
        None => Ok(None),
    }
}

/// The single row for the identity pair, `None` when the parent holds no
/// such task.
pub async fn get_in_parent(
    conn: &Connection,
    parent_session_id: &str,
    task_id: &str,
) -> Result<Option<SubagentTaskRecord>> {
    one_for(conn, SELECT_BY_PAIR, params![parent_session_id, task_id]).await
}

/// Id-first lookup: when several parents reused the id, the most recently
/// inserted row (`seq DESC`) wins, so the result is deterministic.
pub async fn get_by_task_id(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<SubagentTaskRecord>> {
    one_for(conn, SELECT_BY_TASK_ID, params![task_id]).await
}

#[cfg(test)]
mod tests {
    use super::{cancel, complete, create, get_by_task_id, get_in_parent, list, list_meta};
    use crate::store::Store;
    use crate::turso_store::TursoStore;
    use crate::types::{SessionMeta, SubagentStatus, SubagentTaskRecord};

    fn session(id: &str) -> SessionMeta {
        SessionMeta {
            kind: None,
            id: id.into(),
            title: Some(id.into()),
            agent: Some("build".into()),
            model: Some("m".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
        }
    }

    fn task(task_id: &str) -> SubagentTaskRecord {
        SubagentTaskRecord {
            task_id: task_id.into(),
            name: None,
            parent_session_id: "p1".into(),
            child_session_id: "c1".into(),
            parent_message_id: None,
            agent: "build".into(),
            prompt: "delegate".into(),
            result: None,
            status: SubagentStatus::Running,
            ok: None,
            started_at: 0,
            completed_at: None,
        }
    }

    #[tokio::test]
    async fn cancel_can_override_terminal_for_timeout_recovery() {
        // The timeout handler in execute.rs intentionally calls cancel AFTER
        // the child's cleanup may have called complete (Completed or Failed).
        // This override (terminal -> Cancelled) is legitimate and must succeed:
        // CANCEL has no status guard so the timeout recovery path works.
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();

        create(&conn, &task("t1")).await.unwrap();
        complete(&conn, "p1", "t1", "child-finished-ok", true)
            .await
            .unwrap();
        // Timeout override: Completed -> Cancelled (must succeed).
        cancel(&conn, "p1", "t1").await.unwrap();
        let rec = get_by_task_id(&conn, "t1")
            .await
            .unwrap()
            .expect("task must exist");
        assert_eq!(
            rec.status,
            SubagentStatus::Cancelled,
            "timeout override must set Cancelled even from Completed"
        );
    }

    #[tokio::test]
    async fn complete_allows_cancelled_to_completed_resume_path() {
        // resume_and_replay replays a Cancelled task and calls complete to
        // transition it Cancelled -> Completed. The COMPLETE guard allows
        // transitions from both 'running' and 'cancelled' (but not from
        // terminal states like 'completed' or 'failed').
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();

        create(&conn, &task("t2")).await.unwrap();
        // Running -> Cancelled (interrupt)
        cancel(&conn, "p1", "t2").await.unwrap();
        // Cancelled -> Completed (resume_and_replay path)
        complete(&conn, "p1", "t2", "replayed-result", true)
            .await
            .unwrap();

        let rec = get_by_task_id(&conn, "t2")
            .await
            .unwrap()
            .expect("task must exist");
        assert_eq!(
            rec.status,
            SubagentStatus::Completed,
            "Cancelled -> Completed via resume must succeed"
        );
        assert_eq!(rec.result.as_deref(), Some("replayed-result"));
    }

    #[tokio::test]
    async fn create_get_roundtrips_the_alias() {
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();

        let mut rec = task("t-name");
        rec.name = Some("amber-otter".into());
        create(&conn, &rec).await.unwrap();
        let got = get_by_task_id(&conn, "t-name").await.unwrap().unwrap();
        assert_eq!(got.name.as_deref(), Some("amber-otter"));
    }

    #[tokio::test]
    async fn legacy_rows_keep_the_alias_null() {
        // The v43 migration adds `name` as nullable; rows written before it
        // must read back with `name == None` (not Some("") or an error).
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();
        create(&conn, &task("t-legacy")).await.unwrap();
        let got = get_by_task_id(&conn, "t-legacy").await.unwrap().unwrap();
        assert_eq!(got.name, None);
    }

    #[tokio::test]
    async fn duplicate_task_id_in_one_parent_is_rejected() {
        // The (parent_session_id, task_id) unique index is the identity
        // contract behind the result readback: one row per tool call.
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();
        create(&conn, &task("t-dup")).await.unwrap();
        let again = create(&conn, &task("t-dup")).await;
        assert!(
            again.is_err(),
            "duplicate (parent, task_id) must violate the unique index"
        );
        // The identity is the PAIR: another parent session may reuse the id
        // (call ids are parent-scoped in practice, and every readback lookup
        // filters by parent first). Same pair => rejected; new pair => fine.
        store.create_session(&session("p2")).await.unwrap();
        let mut other = task("t-dup");
        other.parent_session_id = "p2".into();
        assert!(
            create(&conn, &other).await.is_ok(),
            "a distinct parent may hold the same task id"
        );
    }

    #[tokio::test]
    async fn complete_does_not_overwrite_completed_terminal_state() {
        // A late complete must not clobber an already-completed task.
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();

        create(&conn, &task("t3")).await.unwrap();
        complete(&conn, "p1", "t3", "first-result", true)
            .await
            .unwrap();
        // Late complete with different result: rejected by the status guard
        // (0 rows affected) and surfaced as an error, not a silent no-op.
        let late = complete(&conn, "p1", "t3", "late-result", false).await;
        assert!(late.is_err(), "late complete on terminal task must error");

        let rec = get_by_task_id(&conn, "t3")
            .await
            .unwrap()
            .expect("task must exist");
        assert_eq!(
            rec.status,
            SubagentStatus::Completed,
            "first completion must survive a late complete"
        );
        assert_eq!(rec.result.as_deref(), Some("first-result"));
        assert!(rec.ok.unwrap_or(false));
    }
    /// Two parent sessions reuse the same provider tool_call id (allowed by
    /// the `(parent_session_id, task_id)` unique key). Every write is scoped
    /// to the pair, so parent-1's completion / cancellation must never touch
    /// parent-2's row -- the id-only UPDATE used to clobber it.
    #[tokio::test]
    async fn cross_parent_same_task_id_is_isolated_on_complete_and_cancel() {
        let store = TursoStore::open_memory().await.unwrap();
        for id in ["p1", "c1", "p2", "c2"] {
            store.create_session(&session(id)).await.unwrap();
        }
        let conn = store.conn().await.unwrap();
        let mut other = task("shared");
        other.parent_session_id = "p2".into();
        other.child_session_id = "c2".into();
        create(&conn, &task("shared")).await.unwrap();
        create(&conn, &other).await.unwrap();

        // Complete through parent-1: parent-2's row keeps its own state.
        complete(&conn, "p1", "shared", "p1 result", true)
            .await
            .unwrap();
        let p2 = get_in_parent(&conn, "p2", "shared")
            .await
            .unwrap()
            .expect("p2 row");
        assert_eq!(
            p2.status,
            SubagentStatus::Running,
            "p1's complete must not reach p2"
        );
        assert_eq!(p2.result, None, "p2's result must stay unset");
        let p1 = get_in_parent(&conn, "p1", "shared")
            .await
            .unwrap()
            .expect("p1 row");
        assert_eq!(p1.result.as_deref(), Some("p1 result"));

        // Cancel through parent-2: parent-1's completed row stays Completed.
        cancel(&conn, "p2", "shared").await.unwrap();
        let p1 = get_in_parent(&conn, "p1", "shared")
            .await
            .unwrap()
            .expect("p1 row");
        assert_eq!(
            p1.status,
            SubagentStatus::Completed,
            "p2's cancel must not reach p1"
        );
        let p2 = get_in_parent(&conn, "p2", "shared")
            .await
            .unwrap()
            .expect("p2 row");
        assert_eq!(p2.status, SubagentStatus::Cancelled);

        // A parent that never held the id resolves to None, never to the
        // other session's row.
        store.create_session(&session("p3")).await.unwrap();
        assert!(get_in_parent(&conn, "p3", "shared")
            .await
            .unwrap()
            .is_none());
    }

    /// The pair must exist: a wrong parent (or an unknown id) is an error,
    /// not a silent no-op, and leaves the real row untouched.
    #[tokio::test]
    async fn complete_and_cancel_on_a_missing_pair_error_and_write_nothing() {
        let store = TursoStore::open_memory().await.unwrap();
        for id in ["p1", "c1", "p9"] {
            store.create_session(&session(id)).await.unwrap();
        }
        let conn = store.conn().await.unwrap();
        create(&conn, &task("t-owned")).await.unwrap();
        let wrong_parent = complete(&conn, "p9", "t-owned", "x", true).await;
        assert!(
            wrong_parent.is_err(),
            "a parent that does not own the id must error"
        );
        let unknown = complete(&conn, "p1", "t-unknown", "x", true).await;
        assert!(unknown.is_err(), "an unknown id must error");
        assert!(cancel(&conn, "p9", "t-owned").await.is_err());
        let rec = get_by_task_id(&conn, "t-owned")
            .await
            .unwrap()
            .expect("row survives");
        assert_eq!(rec.status, SubagentStatus::Running);
        assert_eq!(rec.result, None);
    }

    /// `list_meta` is the metadata-only list: same rows, same order, but the
    /// stored `result` text is never carried (every record: `result: None`),
    /// while `list` still returns it.
    #[tokio::test]
    async fn list_meta_never_carries_the_result_column() {
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("p1")).await.unwrap();
        store.create_session(&session("c1")).await.unwrap();
        let conn = store.conn().await.unwrap();
        let mut named = task("t-meta");
        named.name = Some("calm-heron".into());
        create(&conn, &task("t-run")).await.unwrap();
        create(&conn, &named).await.unwrap();
        complete(&conn, "p1", "t-meta", "big stored result", true)
            .await
            .unwrap();

        let meta = list_meta(&conn, "p1").await.unwrap();
        let ids: Vec<&str> = meta.iter().map(|t| t.task_id.as_str()).collect();
        assert_eq!(ids, ["t-run", "t-meta"], "insertion order is preserved");
        assert!(
            meta.iter().all(|t| t.result.is_none()),
            "result must not be read"
        );
        assert_eq!(meta[1].name.as_deref(), Some("calm-heron"));
        assert_eq!(meta[1].status, SubagentStatus::Completed);

        let full = list(&conn, "p1").await.unwrap();
        assert_eq!(full[1].result.as_deref(), Some("big stored result"));
        let scoped = get_in_parent(&conn, "p1", "t-meta")
            .await
            .unwrap()
            .expect("pair read");
        assert_eq!(scoped.result.as_deref(), Some("big stored result"));
    }

    /// `get_by_task_id` is id-first (no parent): with the id reused across
    /// parents the most recently inserted row wins, deterministically.
    #[tokio::test]
    async fn get_by_task_id_prefers_the_most_recent_row() {
        let store = TursoStore::open_memory().await.unwrap();
        for id in ["p1", "c1", "p2", "c2", "p3", "c3"] {
            store.create_session(&session(id)).await.unwrap();
        }
        let conn = store.conn().await.unwrap();
        for parent in ["p1", "p2", "p3"] {
            let mut rec = task("dup");
            rec.parent_session_id = parent.into();
            rec.child_session_id = parent.replace('p', "c");
            create(&conn, &rec).await.unwrap();
        }
        for _ in 0..3 {
            let got = get_by_task_id(&conn, "dup").await.unwrap().expect("row");
            assert_eq!(got.parent_session_id, "p3", "highest seq wins every time");
        }
        assert!(get_by_task_id(&conn, "nope").await.unwrap().is_none());
    }
}
