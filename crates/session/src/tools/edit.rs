use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{json, Tool, ToolContext, ToolOutput};
use serde_json::Value;

/// Maximum file size eligible for in-memory exact string replacement (16 MiB).
pub(crate) const MAX_EDIT_BYTES: u64 = 16 * 1024 * 1024;

static EDIT_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }
    fn description(&self) -> &str {
        "Performs an exact string replacement in an existing file. old_string must match exactly once (unless replace_all). Fails if the match is not found or is ambiguous."
    }
    fn parameters(&self) -> Value {
        let mut props = serde_json::Map::new();
        props.insert("path".into(), json::prop_str("Path of the file to edit."));
        props.insert(
            "old_string".into(),
            json::prop_str("The exact text to replace."),
        );
        props.insert("new_string".into(), json::prop_str("The replacement text."));
        props.insert("replace_all".into(), serde_json::json!({ "type": "boolean", "description": "Replace every occurrence. Default false." }));
        json::object_schema(Value::Object(props), &["path", "old_string", "new_string"])
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        execute_as(input, ctx, None).await
    }
}

/// Resolve the physical write target: if `path` is a symlink, edit its resolved
/// target atomically so the symlink itself is preserved rather than replaced.
fn resolve_write_target(path: &Path) -> PathBuf {
    let is_symlink = std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_symlink {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    }
}

/// Atomically replace `target` via a unique same-directory temp file, preserving
/// `permissions`, flushing file bytes with `sync_all`, renaming into place, and
/// best-effort syncing the parent directory.
fn atomic_replace_preserving_mode(
    target: &Path,
    bytes: &[u8],
    permissions: std::fs::Permissions,
) -> std::io::Result<()> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let pid = std::process::id();
    let mut attempts = 0u32;
    let (tmp_path, mut tmp_file) = loop {
        let seq = EDIT_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.opencoder-edit-{pid}-{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempts < 16 => {
                attempts += 1;
                continue;
            }
            Err(e) => return Err(e),
        }
    };

    let write_res = (|| -> std::io::Result<()> {
        tmp_file.set_permissions(permissions)?;
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        opencoder_core::platform::fs::replace(&tmp_path, target)?;
        let _ = opencoder_core::platform::fs::sync_directory(parent);
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

fn read_bounded_utf8(
    path: &Path,
    max_bytes: u64,
) -> Result<(String, std::fs::Permissions), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("edit {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("edit {}: not a regular file", path.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "edit {}: file size {} bytes exceeds edit limit ({} bytes)",
            path.display(),
            meta.len(),
            max_bytes
        ));
    }
    let file = File::open(path).map_err(|e| format!("edit {}: {e}", path.display()))?;
    let fmeta = file
        .metadata()
        .map_err(|e| format!("edit {}: {e}", path.display()))?;
    if !fmeta.is_file() {
        return Err(format!("edit {}: not a regular file", path.display()));
    }
    let mut raw = Vec::with_capacity((fmeta.len() as usize).min(max_bytes as usize));
    file.take(max_bytes + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("edit {}: {e}", path.display()))?;
    if raw.len() as u64 > max_bytes {
        return Err(format!(
            "edit {}: file grew beyond edit limit ({} bytes)",
            path.display(),
            max_bytes
        ));
    }
    let content = String::from_utf8(raw)
        .map_err(|e| format!("edit {}: file is not valid UTF-8 ({e})", path.display()))?;
    Ok((content, fmeta.permissions()))
}

pub(crate) async fn execute_as(
    input: Value,
    ctx: &ToolContext,
    run_as: Option<&opencoder_core::platform::RunAsIdentity>,
) -> Result<ToolOutput> {
    let path = input.get("path").and_then(|v| v.as_str()).unwrap_or("");
    if path.is_empty() {
        return Ok(ToolOutput::err("edit requires a non-empty 'path'"));
    }
    let old_string = input
        .get("old_string")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    if old_string.is_empty() {
        return Ok(ToolOutput::err("edit requires a non-empty 'old_string'"));
    }
    let new_string = input
        .get("new_string")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let replace_all = input
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let full = super::read::resolve(ctx, path);
    let out = super::fs_identity::run_as_fs(run_as.cloned(), move || -> ToolOutput {
        let (content, permissions) = match read_bounded_utf8(&full, MAX_EDIT_BYTES) {
            Ok(v) => v,
            Err(e) => return ToolOutput::err(e),
        };
        let count = content.matches(&old_string).count();
        if count == 0 {
            return ToolOutput::err("old_string not found in file");
        }
        if count > 1 && !replace_all {
            return ToolOutput::err(format!(
                "old_string matched {count} times; provide more context or pass replace_all: true"
            ));
        }
        let updated = if replace_all {
            content.replace(&old_string, &new_string)
        } else {
            content.replacen(&old_string, &new_string, 1)
        };
        let target = resolve_write_target(&full);
        match atomic_replace_preserving_mode(&target, updated.as_bytes(), permissions) {
            Ok(()) => ToolOutput::ok(format!(
                "edited {} ({count} replacement(s))",
                full.display()
            )),
            Err(e) => ToolOutput::err(format!("write {}: {e}", full.display())),
        }
    })
    .await?;
    Ok(out)
}

#[cfg(test)]
#[path = "edit_safety_tests.rs"]
mod edit_safety_tests;
