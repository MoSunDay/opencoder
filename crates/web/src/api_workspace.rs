//! Read-only workspace file index and file content endpoints.
//!
//! Strictly confined to `state.workdir`: rejects `..` traversal, absolute
//! paths, `.git` internals, and any symlink (file or intermediate directory)
//! resolving outside the canonical workspace root.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".next",
    "dist",
    ".venv",
    "__pycache__",
];
const DEFAULT_LIST_LIMIT: usize = 500;
const MAX_LIST_LIMIT: usize = 2000;
const MAX_FILE_BYTES: usize = 128 * 1024;

#[derive(Deserialize, Default)]
pub struct WorkspaceFilesQuery {
    pub q: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize, Default)]
pub struct WorkspaceFileQuery {
    pub path: Option<String>,
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn is_ignored_dir_name(name: &str) -> bool {
    IGNORED_DIRS.contains(&name)
}

/// Validate a caller-supplied relative path string and normalize it into
/// clean relative components + POSIX display form. Rejects empty paths,
/// NUL bytes, backslashes, absolute paths, `..`, and `.git` segments.
pub fn normalize_rel_path(raw: &str) -> Result<(PathBuf, String), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path is required");
    }
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return Err("path contains illegal characters");
    }
    if trimmed.starts_with('/') {
        return Err("absolute paths are not allowed");
    }
    let mut rel = PathBuf::new();
    let mut parts: Vec<String> = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or("path must be valid UTF-8")?;
                if s == ".git" {
                    return Err("access to .git is not allowed");
                }
                rel.push(seg);
                parts.push(s.to_string());
            }
            Component::ParentDir => return Err("path traversal (`..`) is not allowed"),
            Component::RootDir | Component::Prefix(_) => {
                return Err("absolute paths are not allowed");
            }
        }
    }
    if parts.is_empty() {
        return Err("path is required");
    }
    Ok((rel, parts.join("/")))
}

/// Resolve a relative path strictly inside `workdir`, rejecting any symlink
/// (file or ancestor directory) whose target escapes the canonical root.
pub fn resolve_workspace_file(
    workdir: &Path,
    raw: &str,
) -> Result<(PathBuf, String), (StatusCode, String)> {
    let (rel, display) =
        normalize_rel_path(raw).map_err(|m| (StatusCode::BAD_REQUEST, m.to_string()))?;
    let canonical_root = fs::canonicalize(workdir).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("workspace root unavailable: {e}"),
        )
    })?;

    // Inspect each prefix component so even a broken or escaping symlink is
    // refused with 403 rather than leaking existence via 404.
    let mut cursor = canonical_root.clone();
    for comp in rel.components() {
        cursor.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cursor) {
            if meta.file_type().is_symlink() {
                let target = fs::canonicalize(&cursor).map_err(|_| {
                    (
                        StatusCode::FORBIDDEN,
                        "symlink target outside workspace or unreadable".to_string(),
                    )
                })?;
                if !target.starts_with(&canonical_root) {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "path escapes workspace root".to_string(),
                    ));
                }
            }
        }
    }

    let candidate = canonical_root.join(&rel);
    let canonical = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err((StatusCode::NOT_FOUND, format!("file not found: {display}")));
        }
        Err(e) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("resolve file: {e}"),
            ));
        }
    };
    if !canonical.starts_with(&canonical_root) {
        return Err((
            StatusCode::FORBIDDEN,
            "path escapes workspace root".to_string(),
        ));
    }
    let meta = fs::metadata(&canonical).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("stat file: {e}"),
        )
    })?;
    if !meta.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("path is not a regular file: {display}"),
        ));
    }
    Ok((canonical, display))
}

struct WalkCtx<'a> {
    canonical_root: &'a Path,
    query_lower: Option<&'a str>,
    limit: usize,
    visited_dirs: HashSet<PathBuf>,
    out: Vec<String>,
    truncated: bool,
}

fn walk_dir(ctx: &mut WalkCtx<'_>, dir: &Path, prefix: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            Some((name, entry.path()))
        })
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in children {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = meta.file_type().is_symlink();
        let resolved = if is_symlink {
            let Ok(target) = fs::canonicalize(&path) else {
                continue;
            };
            if !target.starts_with(ctx.canonical_root) {
                continue;
            }
            target
        } else {
            path.clone()
        };
        let Ok(target_meta) = fs::metadata(&resolved) else {
            continue;
        };

        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };

        if target_meta.is_dir() {
            if is_ignored_dir_name(&name) {
                continue;
            }
            if !ctx.visited_dirs.insert(resolved.clone()) {
                continue;
            }
            walk_dir(ctx, &resolved, &rel);
            if ctx.truncated {
                return;
            }
        } else if target_meta.is_file() {
            if let Some(needle) = ctx.query_lower {
                if !rel.to_lowercase().contains(needle) {
                    continue;
                }
            }
            if ctx.out.len() >= ctx.limit {
                ctx.truncated = true;
                return;
            }
            ctx.out.push(rel);
        }
    }
}

/// GET /api/workspace/files — list safe relative paths inside `state.workdir`.
pub async fn list_files(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WorkspaceFilesQuery>,
) -> Response {
    let canonical_root = match fs::canonicalize(&state.workdir) {
        Ok(p) => p,
        Err(e) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("workspace root unavailable: {e}"),
            );
        }
    };
    let limit = query
        .limit
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let q_lower = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(canonical_root.clone());
    let mut ctx = WalkCtx {
        canonical_root: &canonical_root,
        query_lower: q_lower.as_deref(),
        limit,
        visited_dirs,
        out: Vec::new(),
        truncated: false,
    };
    walk_dir(&mut ctx, &canonical_root, "");
    Json(json!({ "files": ctx.out, "truncated": ctx.truncated })).into_response()
}

/// GET /api/workspace/file?path=... — read-only UTF-8 preview of a workspace file.
pub async fn read_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WorkspaceFileQuery>,
) -> Response {
    let raw = query.path.as_deref().unwrap_or("");
    let (canonical, display) = match resolve_workspace_file(&state.workdir, raw) {
        Ok(pair) => pair,
        Err((status, msg)) => return json_error(status, msg),
    };
    let file = match File::open(&canonical) {
        Ok(f) => f,
        Err(e) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("open file: {e}"),
            );
        }
    };
    let mut buf = Vec::new();
    if let Err(e) = file.take((MAX_FILE_BYTES + 1) as u64).read_to_end(&mut buf) {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("read file: {e}"),
        );
    }
    let truncated = buf.len() > MAX_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_FILE_BYTES);
    }
    if buf.contains(&0) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "binary files cannot be previewed as text",
        );
    }
    let content = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) if truncated => {
            // Trim trailing incomplete UTF-8 sequence split by the byte cap.
            let valid = e.utf8_error().valid_up_to();
            let bytes = e.into_bytes();
            match String::from_utf8(bytes[..valid].to_vec()) {
                Ok(s) => s,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "file is not valid UTF-8 text",
                    );
                }
            }
        }
        Err(_) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "file is not valid UTF-8 text",
            );
        }
    };
    let bytes = content.len();
    Json(json!({
        "path": display,
        "content": content,
        "bytes": bytes,
        "truncated": truncated,
    }))
    .into_response()
}
