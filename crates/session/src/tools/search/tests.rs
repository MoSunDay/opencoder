use super::*;
use opencoder_core::Tool;
use serde_json::json;
use std::io::Write;

fn ctx_for(dir: &tempfile::TempDir) -> ToolContext {
    ToolContext {
        extra_env: Vec::new(),
        session_id: "test".into(),
        message_id: "test".into(),
        agent: "explore".into(),
        working_dir: dir.path().to_path_buf(),
        max_output: 4096,
        proxy: None,
        tools_path: None,
    }
}

#[tokio::test]
async fn search_finds_matching_content() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = std::fs::File::create(dir.path().join("greet.rs")).unwrap();
    writeln!(f, "fn main() {{").unwrap();
    writeln!(f, "    println!(\"hello world\");").unwrap();
    writeln!(f, "}}").unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tool
        .execute(json!({ "pattern": "hello world" }), &ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "expected success, got: {}", out.content);
    // Match line is line 2 in `greet.rs`; expect `greet.rs:2: ...hello world...`.
    assert!(
        out.content.contains("greet.rs:2:"),
        "expected match path:line marker, got: {}",
        out.content
    );
    assert!(
        out.content.contains("hello world"),
        "expected match content, got: {}",
        out.content
    );
}

#[tokio::test]
async fn search_no_matches_returns_ok() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = std::fs::File::create(dir.path().join("f.txt")).unwrap();
    writeln!(f, "alpha").unwrap();
    writeln!(f, "beta").unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tool
        .execute(json!({ "pattern": "this_pattern_does_not_exist" }), &ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "no matches is not an error");
    assert_eq!(out.content, "no matches");
}

#[tokio::test]
async fn search_empty_pattern_returns_error() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tool.execute(json!({ "pattern": "" }), &ctx).await.unwrap();
    assert!(out.is_error, "empty pattern must be an error");
    assert!(out.content.contains("non-empty"));
}

/// Procfs-style blowup: a chain of distinct directories, each reached by
/// two sibling symlinks, ending in a non-matching file. Every hop is a
/// *different* directory, so ancestor-chain loop detection never fires and
/// there is no match cap to short-circuit; without the re-entry guard the
/// walker explores 2^N paths (2^25 here) and pins a core. With the guard
/// it must finish in milliseconds and report no matches.
#[cfg(unix)]
#[tokio::test]
async fn search_terminates_on_distinct_hop_link_fanout() {
    let dir = tempfile::tempdir().unwrap();
    let mut prev = dir.path().join("lvl0");
    std::fs::create_dir(&prev).unwrap();
    for i in 1..=25u32 {
        let next = dir.path().join(format!("lvl{i}"));
        std::fs::create_dir(&next).unwrap();
        std::os::unix::fs::symlink(&next, prev.join("x")).unwrap();
        std::os::unix::fs::symlink(&next, prev.join("y")).unwrap();
        prev = next;
    }
    writeln!(
        std::fs::File::create(prev.join("end.txt")).unwrap(),
        "unrelated"
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        tool.execute(json!({ "pattern": "never_matches_anything" }), &ctx),
    )
    .await
    .expect("search must terminate on link fan-out")
    .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(out.content, "no matches");
}

/// A plain a->b->a symlink cycle must terminate and still find matches.
#[cfg(unix)]
#[tokio::test]
async fn search_terminates_on_symlink_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    let mut f = std::fs::File::create(a.join("f.txt")).unwrap();
    writeln!(f, "cycle needle").unwrap();
    std::os::unix::fs::symlink(&b, a.join("to_b")).unwrap();
    std::os::unix::fs::symlink(&a, b.join("to_a")).unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        tool.execute(json!({ "pattern": "cycle needle" }), &ctx),
    )
    .await
    .expect("search must terminate on symlink cycle")
    .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.contains("cycle needle"), "{}", out.content);
}

/// Several sibling links into the same physical directory: links are
/// followed, but the target must be searched exactly once.
#[cfg(unix)]
#[tokio::test]
async fn search_no_dir_reentry_via_sibling_links() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let mut f = std::fs::File::create(real.join("needle.txt")).unwrap();
    writeln!(f, "golden needle").unwrap();
    for l in ["l1", "l2", "l3"] {
        std::os::unix::fs::symlink(&real, dir.path().join(l)).unwrap();
    }
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tool
        .execute(json!({ "pattern": "golden needle" }), &ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    let hits = out
        .content
        .lines()
        .filter(|l| l.contains("golden needle"))
        .count();
    assert_eq!(
        hits, 1,
        "a physical dir must be searched exactly once, got: {}",
        out.content
    );
}

/// Following is preserved: a symlinked directory passed as `path` still
/// gets searched.
#[cfg(unix)]
#[tokio::test]
async fn search_follows_symlinked_base_dir() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let mut f = std::fs::File::create(real.join("greet.txt")).unwrap();
    writeln!(f, "via link").unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join("lnk")).unwrap();
    let ctx = ctx_for(&dir);
    let tool = SearchTool;
    let out = tool
        .execute(json!({ "pattern": "via link", "path": "lnk" }), &ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.contains("via link"), "{}", out.content);
}

#[test]
fn parallel_search_is_deterministic_and_cancels_under_50ms() {
    let dir = tempfile::tempdir().unwrap();
    for d in 0..8usize {
        let sub = dir.path().join(format!("dir_{d:02}"));
        std::fs::create_dir_all(&sub).unwrap();
        for f in 0..25usize {
            let content = format!("header\nmatch_token_{d}_{f}\nfooter\n");
            std::fs::write(sub.join(format!("file_{f:02}.rs")), content).unwrap();
        }
    }
    let matcher_1 = RegexMatcherBuilder::new().build("match_token_").unwrap();
    let matcher_n = RegexMatcherBuilder::new().build("match_token_").unwrap();
    let out_1 = parallel::search_directory(
        dir.path(),
        matcher_1,
        Some("*.rs"),
        256 * 1024,
        CancellationToken::new(),
        1,
    );
    let out_n = parallel::search_directory(
        dir.path(),
        matcher_n,
        Some("*.rs"),
        256 * 1024,
        CancellationToken::new(),
        8,
    );
    assert!(!out_1.is_error && !out_n.is_error);
    assert_eq!(
        out_1.content, out_n.content,
        "parallel search output must be byte-for-byte deterministic vs 1-thread"
    );

    // Pre-cancelled token exits immediately (<50ms).
    let cancel = CancellationToken::new();
    cancel.cancel();
    let t0 = std::time::Instant::now();
    let matcher_c = RegexMatcherBuilder::new().build("match_token_").unwrap();
    let _ = parallel::search_directory(dir.path(), matcher_c, None, 65536, cancel, 8);
    assert!(
        t0.elapsed() < std::time::Duration::from_millis(50),
        "cancelled parallel search took {:?}",
        t0.elapsed()
    );
}

#[test]
fn parallel_search_10k_files_benchmark() {
    use std::time::Instant;

    let dir = tempfile::tempdir().unwrap();
    let payload =
        "fn process_item(value: usize) -> usize { value.wrapping_mul(31) ^ 0x5A5A }\n".repeat(32);
    const DIRS: usize = 40;
    const FILES_PER_DIR: usize = 250; // 10,000 files (~23 MB total)
    let total_files = DIRS * FILES_PER_DIR;
    for d in 0..DIRS {
        let sub = dir.path().join(format!("mod_{d:03}"));
        std::fs::create_dir_all(&sub).unwrap();
        for f in 0..FILES_PER_DIR {
            let p = sub.join(format!("src_{f:04}.rs"));
            if d == 20 && f == 125 {
                std::fs::write(&p, format!("{payload}const RARE_NEEDLE_04_1: u64 = 42;\n"))
                    .unwrap();
            } else {
                std::fs::write(&p, &payload).unwrap();
            }
        }
    }

    let pattern = r"RARE_NEEDLE_04_1|NONEXISTENT_COMPLEX_REGEX_[0-9]{4}_[A-Z]+";
    let threads = parallel::default_threads();

    // Warm page cache once so both single-thread and parallel measure pure CPU/walk speed.
    let m_warm = RegexMatcherBuilder::new().build(pattern).unwrap();
    let _ = parallel::search_directory(
        dir.path(),
        m_warm,
        None,
        65536,
        CancellationToken::new(),
        threads,
    );

    let t1 = Instant::now();
    let m1 = RegexMatcherBuilder::new().build(pattern).unwrap();
    let out_serial =
        parallel::search_directory(dir.path(), m1, None, 65536, CancellationToken::new(), 1);
    let serial_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let t2 = Instant::now();
    let m2 = RegexMatcherBuilder::new().build(pattern).unwrap();
    let out_parallel = parallel::search_directory(
        dir.path(),
        m2,
        None,
        65536,
        CancellationToken::new(),
        threads,
    );
    let parallel_ms = t2.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(out_serial.content, out_parallel.content);
    assert!(out_parallel.content.contains("RARE_NEEDLE_04_1"));

    let speedup = serial_ms / parallel_ms.max(0.01);
    let report = serde_json::json!({
        "dataset": {
            "files": total_files,
            "dirs": DIRS,
            "file_bytes": payload.len()
        },
        "threads": threads,
        "serial_1_thread_ms": serial_ms,
        "parallel_walk_ms": parallel_ms,
        "speedup": speedup,
        "output_match": out_serial.content == out_parallel.content
    });
    println!(
        "SEARCH_PARALLEL_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_SEARCH_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
    assert!(
        speedup >= 3.0,
        "expected strong parallel speedup across {threads} threads, got {speedup:.2}x (serial={serial_ms:.2}ms, parallel={parallel_ms:.2}ms)"
    );
}
