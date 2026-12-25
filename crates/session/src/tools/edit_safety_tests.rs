//! Safety regression tests for `edit`, `read`, and `search` file tools.

use std::path::Path;

use opencoder_core::{Tool, ToolContext};
use serde_json::json;

use super::{EditTool, MAX_EDIT_BYTES};
use crate::tools::read::ReadTool;
use crate::tools::search::SearchTool;

fn ctx_for(root: &Path) -> ToolContext {
    ToolContext {
        extra_env: vec![],
        session_id: "safety".into(),
        message_id: "safety".into(),
        agent: "act".into(),
        working_dir: root.to_path_buf(),
        max_output: 65536,
        proxy: None,
        tools_path: None,
    }
}

#[tokio::test]
async fn edit_rejects_empty_old_string_without_corrupting_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.txt");
    std::fs::write(&file, "hello world\n").unwrap();
    let ctx = ctx_for(dir.path());

    for replace_all in [false, true] {
        let out = EditTool
            .execute(
                json!({
                    "path": "sample.txt",
                    "old_string": "",
                    "new_string": "CORRUPT",
                    "replace_all": replace_all
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.is_error,
            "empty old_string must fail (replace_all={replace_all})"
        );
        assert!(out.content.contains("non-empty"), "{}", out.content);
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello world\n");
}

#[tokio::test]
async fn edit_rejects_empty_path_and_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let ctx = ctx_for(dir.path());

    let empty = EditTool
        .execute(
            json!({"path": "", "old_string": "a", "new_string": "b"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(empty.is_error);

    let subdir = EditTool
        .execute(
            json!({"path": "sub", "old_string": "a", "new_string": "b"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(subdir.is_error);
    assert!(
        subdir.content.contains("regular file"),
        "{}",
        subdir.content
    );
}

#[tokio::test]
async fn edit_rejects_oversized_file_beyond_cap() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("huge.txt");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_EDIT_BYTES + 1)
        .unwrap();
    let ctx = ctx_for(dir.path());

    let out = EditTool
        .execute(
            json!({"path": "huge.txt", "old_string": "a", "new_string": "b"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(out.is_error, "oversized file must be rejected");
    assert!(
        out.content.contains("exceeds edit limit"),
        "{}",
        out.content
    );
}

#[cfg(unix)]
#[tokio::test]
async fn edit_atomic_write_preserves_permissions_and_leaves_no_temp_files() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cfg.txt");
    std::fs::write(&file, "alpha=1\nbeta=2\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    let ctx = ctx_for(dir.path());

    let out = EditTool
        .execute(
            json!({"path": "cfg.txt", "old_string": "alpha=1", "new_string": "alpha=42"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "alpha=42\nbeta=2\n"
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640, "original permissions must be preserved");
    let entries: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["cfg.txt".to_string()]);
}

#[cfg(unix)]
#[tokio::test]
async fn edit_through_symlink_updates_target_without_replacing_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.txt");
    let link = dir.path().join("link.txt");
    std::fs::write(&target, "before\n").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let ctx = ctx_for(dir.path());

    let out = EditTool
        .execute(
            json!({"path": "link.txt", "old_string": "before", "new_string": "after"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "symlink itself must stay a symlink"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "after\n");
}

#[cfg(unix)]
#[tokio::test]
async fn read_rejects_directory_and_fifo_without_blocking() {
    use std::ffi::CString;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    let fifo = dir.path().join("pipe.fifo");
    let c_fifo = CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    let ctx = ctx_for(dir.path());

    let dir_out = ReadTool
        .execute(json!({"path": "folder"}), &ctx)
        .await
        .unwrap();
    assert!(dir_out.is_error);
    assert!(
        dir_out.content.contains("regular file"),
        "{}",
        dir_out.content
    );

    let fifo_out = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        ReadTool.execute(json!({"path": "pipe.fifo"}), &ctx),
    )
    .await
    .expect("read on FIFO must not block")
    .unwrap();
    assert!(fifo_out.is_error);
    assert!(
        fifo_out.content.contains("regular file"),
        "{}",
        fifo_out.content
    );
}

#[tokio::test]
async fn read_bounded_streams_multi_megabyte_file_accurately() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("large.log");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
    use std::io::Write;
    for i in 1..=200_000 {
        writeln!(f, "entry-{i:06}-payload-line").unwrap();
    }
    f.flush().unwrap();
    let ctx = ctx_for(dir.path());

    let out = ReadTool
        .execute(
            json!({"path": "large.log", "offset": 150_000, "limit": 5}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("150000: entry-150000-payload-line"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("150004: entry-150004-payload-line"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("total_lines: 200000"),
        "{}",
        out.content
    );
    assert!(out.content.contains("lines_read: 5"), "{}", out.content);
}

#[cfg(unix)]
#[tokio::test]
async fn search_directory_skips_unsearchable_sibling_and_preserves_valid_matches() {
    let dir = tempfile::tempdir().unwrap();
    // Sibling with >1 MiB single line causes bounded::search_file to fail with heap-limit error
    // regardless of whether tests run as root or an unprivileged user.
    std::fs::write(
        dir.path().join("a_oversized.txt"),
        vec![b'x'; 2 * 1024 * 1024],
    )
    .unwrap();
    // Broken symlink alongside valid text file.
    std::os::unix::fs::symlink(
        dir.path().join("nonexistent"),
        dir.path().join("b_broken.txt"),
    )
    .unwrap();
    std::fs::write(dir.path().join("c_good.txt"), "alpha\nneedle_ok\nomega\n").unwrap();
    let ctx = ctx_for(dir.path());

    let out = SearchTool
        .execute(json!({"pattern": "needle_ok"}), &ctx)
        .await
        .unwrap();
    assert!(
        !out.is_error,
        "directory search must not abort on one bad child: {}",
        out.content
    );
    assert!(
        out.content.contains("c_good.txt:2: needle_ok"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("skipped 1 unreadable file(s)"),
        "{}",
        out.content
    );
}
