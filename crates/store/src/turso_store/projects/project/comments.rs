//! Ordered, idempotent note persistence under the project's existing write lock.
use crate::project::comments::{Comment, CommentError, CommentPage, CommentQuery, NewComment};
use anyhow::{Context, Result};
use opencoder_database::{execute_cached, query_cached};
use turso::{params, Connection};

#[path = "comments/mutations.rs"]
pub(super) mod mutations;

const COLS: &str = "c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md";
const SOURCE: &str =
    "project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq";
const COMMENT_BY_REQUEST_SQL: &str = "SELECT c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md FROM project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq WHERE c.todo_id=? AND c.submitted_by=? AND c.request_id=?";
const COMMENT_PAGE_BEFORE_SQL: &str = "SELECT c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md FROM project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq WHERE c.todo_id=? AND c.seq<? ORDER BY c.seq DESC LIMIT ?";
const COMMENT_PAGE_AFTER_SQL: &str = "SELECT c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md FROM project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq WHERE c.todo_id=? AND c.seq>? ORDER BY c.seq ASC LIMIT ?";
const COMMENT_PAGE_TAIL_SQL: &str = "SELECT c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md FROM project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq WHERE c.todo_id=? AND c.seq>? ORDER BY c.seq DESC LIMIT ?";

pub(crate) async fn initialize(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS project_todo_comments (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        todo_id TEXT NOT NULL, request_id TEXT NOT NULL, body_md TEXT NOT NULL,
        author_kind TEXT NOT NULL CHECK(author_kind IN ('user','capability')),
        author_id TEXT NOT NULL, author_name TEXT NOT NULL, capability_kind TEXT,
        submitted_by TEXT NOT NULL, execution_id TEXT, created_at INTEGER NOT NULL,
        UNIQUE(todo_id,submitted_by,request_id))",
        (),
    )
    .await?;
    conn.execute("CREATE INDEX IF NOT EXISTS project_todo_comments_page ON project_todo_comments(todo_id,seq)", ()).await?;
    conn.execute(
        "CREATE TRIGGER IF NOT EXISTS project_todo_comments_delete
        AFTER DELETE ON project_todos BEGIN
        DELETE FROM project_todo_comments WHERE todo_id=OLD.id; END",
        (),
    )
    .await?;
    mutations::initialize(conn).await?;
    Ok(())
}

fn record(row: &turso::Row) -> Result<Comment> {
    Ok(Comment {
        seq: row.get(0)?,
        revision: row.get(11)?,
        updated_at: row.get(12)?,
        original_body_md: row.get(13)?,
        entry: NewComment {
            todo_id: row.get(1)?,
            request_id: row.get(2)?,
            body_md: row.get(3)?,
            author_kind: row.get(4)?,
            author_id: row.get(5)?,
            author_name: row.get(6)?,
            capability_kind: row.get(7)?,
            submitted_by: row.get(8)?,
            execution_id: row.get(9)?,
            created_at: row.get(10)?,
        },
    })
}

pub async fn request(
    conn: &Connection,
    todo: &str,
    user: &str,
    id: &str,
) -> Result<Option<Comment>> {
    let mut rows = query_cached(conn, COMMENT_BY_REQUEST_SQL, params![todo, user, id]).await?;
    let comment = rows.next().await?.as_ref().map(record).transpose()?;
    drop(rows);
    if let Some(comment) = comment {
        Ok(Some(comment))
    } else {
        mutations::check_deleted_request(conn, todo, user, id).await?;
        Ok(None)
    }
}

pub async fn page(
    conn: &Connection,
    todo: &str,
    query: CommentQuery,
) -> Result<Option<CommentPage>> {
    anyhow::ensure!(query.valid(), "invalid comment pagination");
    if query_cached(
        conn,
        "SELECT 1 FROM project_todos WHERE id=?",
        params![todo],
    )
    .await?
    .next()
    .await?
    .is_none()
    {
        return Ok(None);
    }
    let limit = query.limit.unwrap_or(50);
    let (sql, cursor, reverse) = match (query.before_seq, query.after_seq) {
        (Some(seq), _) => (COMMENT_PAGE_BEFORE_SQL, seq, true),
        (_, Some(seq)) => (COMMENT_PAGE_AFTER_SQL, seq, false),
        _ => (COMMENT_PAGE_TAIL_SQL, 0, true),
    };
    let mut rows = query_cached(conn, sql, params![todo, cursor, (limit + 1) as i64]).await?;
    let mut comments = vec![];
    while let Some(row) = rows.next().await? {
        comments.push(record(&row)?);
    }
    let has_more = comments.len() > limit;
    comments.truncate(limit);
    if reverse {
        comments.reverse();
    }
    Ok(Some(CommentPage { comments, has_more }))
}

pub async fn append(conn: &Connection, entry: &NewComment) -> Result<Comment> {
    super::super::tx::run_tx(conn, "BEGIN IMMEDIATE", || async {
        if query_cached(conn, "SELECT 1 FROM project_todos WHERE id=?", params![entry.todo_id.as_str()]).await?.next().await?.is_none() {
            return Err(CommentError::MissingTodo.into());
        }
        if let Some(old) = request(conn, &entry.todo_id, &entry.submitted_by, &entry.request_id).await? {
            let capability = (entry.author_kind == "capability").then_some(entry.author_id.as_str());
            if !old.matches_input(&entry.body_md, capability, entry.execution_id.as_deref()) { return Err(CommentError::Conflict.into()); }
            return Ok(old);
        }
        if let Some(execution) = &entry.execution_id {
            let mut links = query_cached(conn, "SELECT capability_id FROM project_todo_executions WHERE todo_id=? AND execution_id=?", params![entry.todo_id.as_str(),execution.as_str()]).await?;
            let row = links.next().await?.ok_or(CommentError::InvalidSource)?;
            let capability: Option<String> = row.get(0)?;
            if entry.author_kind == "capability" && capability.as_ref().is_some_and(|id| id != &entry.author_id) { return Err(CommentError::InvalidSource.into()); }
        }
        execute_cached(conn, "INSERT INTO project_todo_comments(todo_id,request_id,body_md,author_kind,author_id,author_name,capability_kind,submitted_by,execution_id,created_at) VALUES(?,?,?,?,?,?,?,?,?,?)", params![entry.todo_id.as_str(),entry.request_id.as_str(),entry.body_md.as_str(),entry.author_kind.as_str(),entry.author_id.as_str(),entry.author_name.as_str(),entry.capability_kind.as_deref(),entry.submitted_by.as_str(),entry.execution_id.as_deref(),entry.created_at]).await?;
        execute_cached(conn, "UPDATE project_todos SET updated_at=MAX(updated_at,?) WHERE id=?", params![entry.created_at,entry.todo_id.as_str()]).await?;
        request(conn, &entry.todo_id, &entry.submitted_by, &entry.request_id).await?.context("inserted comment is missing")
    }).await
}
