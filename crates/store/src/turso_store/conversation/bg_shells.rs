use anyhow::{Context, Result};
use turso::{params, Connection};

use crate::types::{BgShellRecord, BgShellStatus};

const INSERT: &str = "\
INSERT INTO bg_shells \
  (bg_id, session_id, command, workdir, pid, status, exit_code, output_path, started_at, completed_at, summary) \
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";

const COMPLETE: &str = "\
UPDATE bg_shells SET status = ?1, exit_code = ?2, summary = ?3, completed_at = ?4 \
WHERE session_id = ?5 AND bg_id = ?6 AND status = 'running'";

const CANCEL: &str = "\
UPDATE bg_shells \
SET status = 'cancelled', completed_at = COALESCE(completed_at, ?1), summary = COALESCE(?2, summary) \
WHERE session_id = ?3 AND bg_id = ?4 AND status IN ('running', 'cancelled')";

const EXISTS: &str = "\
SELECT 1 FROM bg_shells WHERE session_id = ?1 AND bg_id = ?2 LIMIT 1";

const SELECT_BY_SESSION: &str = "\
SELECT bg_id, session_id, command, workdir, pid, status, exit_code, output_path, started_at, completed_at, summary \
FROM bg_shells WHERE session_id = ?1 ORDER BY seq ASC";

const SELECT_IN_SESSION: &str = "\
SELECT bg_id, session_id, command, workdir, pid, status, exit_code, output_path, started_at, completed_at, summary \
FROM bg_shells WHERE session_id = ?1 AND bg_id = ?2 LIMIT 1";

fn row_to_record(row: &turso::Row) -> Result<BgShellRecord> {
    let pid_i64: i64 = row.get(4)?;
    let status_str: String = row.get(5)?;
    let exit_code = row
        .get::<Option<i64>>(6)?
        .and_then(|v| i32::try_from(v).ok());
    Ok(BgShellRecord {
        bg_id: row.get(0)?,
        session_id: row.get(1)?,
        command: row.get(2)?,
        workdir: row.get(3)?,
        pid: u32::try_from(pid_i64).unwrap_or(0),
        status: BgShellStatus::parse(&status_str),
        exit_code,
        output_path: row.get(7)?,
        started_at: row.get(8)?,
        completed_at: row.get(9)?,
        summary: row.get(10)?,
    })
}

async fn pair_exists(conn: &Connection, session_id: &str, bg_id: &str) -> Result<bool> {
    let mut rows =
        opencoder_database::query_cached(conn, EXISTS, params![session_id, bg_id]).await?;
    Ok(rows.next().await?.is_some())
}

pub async fn create(conn: &Connection, rec: &BgShellRecord) -> Result<()> {
    super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(
            conn,
            INSERT,
            params![
                rec.bg_id.as_str(),
                rec.session_id.as_str(),
                rec.command.as_str(),
                rec.workdir.as_str(),
                i64::from(rec.pid),
                rec.status.as_str(),
                rec.exit_code.map(i64::from),
                rec.output_path.as_str(),
                rec.started_at,
                rec.completed_at,
                rec.summary.as_deref(),
            ],
        )
        .await?;
        Ok(())
    })
    .await
    .context("insert bg_shell")
}

/// Complete `(session_id, bg_id)` as `Completed` (`ok = true`) or `Failed`
/// (`ok = false`). Missing pair errors; an already-terminal row (e.g. already
/// `Cancelled` by a concurrent stop) stays untouched.
pub async fn complete(
    conn: &Connection,
    session_id: &str,
    bg_id: &str,
    ok: bool,
    exit_code: Option<i32>,
    summary: Option<&str>,
) -> Result<()> {
    let status = if ok {
        BgShellStatus::Completed
    } else {
        BgShellStatus::Failed
    };
    let now = opencoder_core::message::now_ms();
    let rows = super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(
            conn,
            COMPLETE,
            params![
                status.as_str(),
                exit_code.map(i64::from),
                summary,
                now,
                session_id,
                bg_id,
            ],
        )
        .await
        .context("update bg_shell completion")
    })
    .await?;
    if rows == 0 && !pair_exists(conn, session_id, bg_id).await? {
        anyhow::bail!("bg_shell not found: {session_id}/{bg_id}");
    }
    Ok(())
}

/// Cancel `(session_id, bg_id)`. Missing pair errors; an already-completed or
/// failed row stays immutable, while a running/cancelled row transitions to or
/// stays `Cancelled` with preserved `completed_at`.
pub async fn cancel(
    conn: &Connection,
    session_id: &str,
    bg_id: &str,
    summary: Option<&str>,
) -> Result<()> {
    let now = opencoder_core::message::now_ms();
    let rows = super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async move {
        opencoder_database::execute_cached(conn, CANCEL, params![now, summary, session_id, bg_id])
            .await
            .context("cancel bg_shell")
    })
    .await?;
    if rows == 0 && !pair_exists(conn, session_id, bg_id).await? {
        anyhow::bail!("bg_shell not found: {session_id}/{bg_id}");
    }
    Ok(())
}

pub async fn list(conn: &Connection, session_id: &str) -> Result<Vec<BgShellRecord>> {
    let mut rows =
        opencoder_database::query_cached(conn, SELECT_BY_SESSION, params![session_id]).await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row_to_record(&row)?);
    }
    Ok(out)
}

pub async fn get_in_session(
    conn: &Connection,
    session_id: &str,
    bg_id: &str,
) -> Result<Option<BgShellRecord>> {
    let mut rows =
        opencoder_database::query_cached(conn, SELECT_IN_SESSION, params![session_id, bg_id])
            .await?;
    match rows.next().await? {
        Some(row) => Ok(Some(row_to_record(&row)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::turso_store::TursoStore;
    use crate::types::SessionMeta;

    fn session(id: &str) -> SessionMeta {
        SessionMeta {
            kind: None,
            id: id.into(),
            title: None,
            agent: None,
            model: None,
            workdir_hash: None,
            created_at: 1,
            updated_at: 1,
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

    fn record(session_id: &str, bg_id: &str) -> BgShellRecord {
        BgShellRecord {
            bg_id: bg_id.into(),
            session_id: session_id.into(),
            command: "echo hi".into(),
            workdir: "/tmp".into(),
            pid: 4242,
            status: BgShellStatus::Running,
            exit_code: None,
            output_path: format!("/tmp/{bg_id}.log"),
            started_at: 1000,
            completed_at: None,
            summary: None,
        }
    }

    #[tokio::test]
    async fn lifecycle_and_cross_session_isolation() {
        let store = TursoStore::open_memory().await.unwrap();
        for id in ["s1", "s2", "s3"] {
            store.create_session(&session(id)).await.unwrap();
        }
        store.create_bg_shell(&record("s1", "bg-1")).await.unwrap();
        store.create_bg_shell(&record("s2", "bg-1")).await.unwrap();
        store.create_bg_shell(&record("s1", "bg-2")).await.unwrap();

        // Complete s1/bg-1: s2/bg-1 remains Running.
        store
            .complete_bg_shell("s1", "bg-1", true, Some(0), Some("ok"))
            .await
            .unwrap();
        let s1_bg1 = store
            .get_bg_shell_in_session("s1", "bg-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s1_bg1.status, BgShellStatus::Completed);
        assert_eq!(s1_bg1.exit_code, Some(0));
        assert_eq!(s1_bg1.summary.as_deref(), Some("ok"));
        assert!(s1_bg1.completed_at.is_some());

        let s2_bg1 = store
            .get_bg_shell_in_session("s2", "bg-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s2_bg1.status, BgShellStatus::Running);

        // Cancel s2/bg-1 and verify late complete does not clobber Cancelled.
        store
            .cancel_bg_shell("s2", "bg-1", Some("stopped by user"))
            .await
            .unwrap();
        store
            .complete_bg_shell("s2", "bg-1", false, Some(143), Some("sigterm"))
            .await
            .unwrap();
        let s2_bg1 = store
            .get_bg_shell_in_session("s2", "bg-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s2_bg1.status, BgShellStatus::Cancelled);
        assert_eq!(s2_bg1.summary.as_deref(), Some("stopped by user"));

        // Fail s1/bg-2 and verify list preserves insertion order.
        store
            .complete_bg_shell("s1", "bg-2", false, Some(2), Some("exit 2"))
            .await
            .unwrap();
        let list = store.list_bg_shells("s1").await.unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.bg_id.as_str()).collect();
        assert_eq!(ids, ["bg-1", "bg-2"]);
        assert_eq!(list[1].status, BgShellStatus::Failed);
        assert_eq!(list[1].exit_code, Some(2));

        // Unrelated session sees nothing.
        assert!(store
            .get_bg_shell_in_session("s3", "bg-1")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn missing_pair_errors_and_delete_session_cascades() {
        let store = TursoStore::open_memory().await.unwrap();
        store.create_session(&session("s1")).await.unwrap();
        store.create_session(&session("s2")).await.unwrap();
        store
            .create_bg_shell(&record("s1", "bg-owned"))
            .await
            .unwrap();

        assert!(store
            .complete_bg_shell("s2", "bg-owned", true, Some(0), None)
            .await
            .is_err());
        assert!(store
            .cancel_bg_shell("s2", "bg-owned", Some("nope"))
            .await
            .is_err());
        assert!(store
            .complete_bg_shell("s1", "bg-missing", true, Some(0), None)
            .await
            .is_err());

        // Duplicate (session_id, bg_id) hits the unique index.
        assert!(store
            .create_bg_shell(&record("s1", "bg-owned"))
            .await
            .is_err());

        // Deleting the session cascades to bg_shells.
        store.delete_session("s1").await.unwrap();
        assert!(store.list_bg_shells("s1").await.unwrap().is_empty());
    }
}
