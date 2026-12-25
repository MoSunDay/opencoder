//! Multi-core parallel directory search built on `ignore::WalkParallel`,
//! 64-sharded `(dev, ino)` symlink-cycle deduplication, per-thread `Searcher`
//! reuse, atomic early cutoff, and deterministic `(rel_path, line)` merge.

use std::collections::HashSet;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use grep_regex::RegexMatcher;
use grep_searcher::{Searcher, Sink, SinkMatch};
use ignore::{DirEntry, ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};
use opencoder_core::{tool::truncate_output, ToolOutput};
use tokio_util::sync::CancellationToken;

use super::{bounded, ov_build, rel_path, MAX_MATCHES};

const SHARDS: usize = 64;
const MAX_THREADS: usize = 12;

/// Resolve default parallel search threads (`available_parallelism().clamp(2, 12)`).
pub(super) fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, MAX_THREADS)
}

/// 64-sharded physical directory identity set for lock-free-contended symlink
/// loop pruning across parallel walker threads.
pub(super) struct ShardedVisited {
    shards: [Mutex<HashSet<(u64, u64)>>; SHARDS],
}

impl ShardedVisited {
    pub(super) fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| Mutex::new(HashSet::new())),
        }
    }

    #[inline]
    fn shard_idx(dev: u64, ino: u64) -> usize {
        let mixed = dev.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ino;
        ((mixed ^ (mixed >> 32)) as usize) & (SHARDS - 1)
    }

    fn insert(&self, id: (u64, u64)) -> bool {
        let idx = Self::shard_idx(id.0, id.1);
        self.shards[idx]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id)
    }

    /// Returns `true` only the first time a physical directory `(dev, ino)` is
    /// seen. Non-directories and un-stat-able entries pass through untouched.
    pub(super) fn dir_first_visit(&self, entry: &DirEntry) -> bool {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            return true;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match entry.metadata() {
                Ok(md) => self.insert((md.dev(), md.ino())),
                Err(_) => true,
            }
        }
        #[cfg(windows)]
        {
            match opencoder_core::platform::fs::directory_identity(entry.path()) {
                Ok(identity) => self.insert(identity),
                Err(_) => true,
            }
        }
        #[cfg(all(not(unix), not(windows)))]
        {
            true
        }
    }
}

struct MatchRow {
    rel: String,
    line: u64,
    formatted: String,
}

#[derive(Default)]
struct MergedState {
    rows: Vec<MatchRow>,
    skipped_errors: usize,
    first_skip: Option<String>,
}

struct SharedSearch {
    base: PathBuf,
    matcher: RegexMatcher,
    cancel: CancellationToken,
    stop: AtomicBool,
    seen_matches: AtomicUsize,
    seen_bytes: AtomicUsize,
    merged: Mutex<MergedState>,
}

struct WorkerBuilder {
    shared: Arc<SharedSearch>,
}

impl<'s> ParallelVisitorBuilder<'s> for WorkerBuilder {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(WorkerVisitor {
            shared: Arc::clone(&self.shared),
            searcher: bounded::searcher(),
            local_rows: Vec::new(),
            local_skipped: 0,
            local_first_skip: None,
        })
    }
}

struct WorkerVisitor {
    shared: Arc<SharedSearch>,
    searcher: Searcher,
    local_rows: Vec<MatchRow>,
    local_skipped: usize,
    local_first_skip: Option<String>,
}

impl Drop for WorkerVisitor {
    fn drop(&mut self) {
        if self.local_rows.is_empty() && self.local_skipped == 0 {
            return;
        }
        let mut merged = self.shared.merged.lock().unwrap_or_else(|e| e.into_inner());
        merged.rows.append(&mut self.local_rows);
        merged.skipped_errors += self.local_skipped;
        if merged.first_skip.is_none() {
            merged.first_skip = self.local_first_skip.take();
        }
    }
}

struct WorkerSink<'a> {
    shared: &'a SharedSearch,
    rel: &'a str,
    local_rows: &'a mut Vec<MatchRow>,
}

impl Sink for WorkerSink<'_> {
    type Error = io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, io::Error> {
        if self.shared.cancel.is_cancelled() || self.shared.stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let line = mat.line_number().unwrap_or(0);
        let text = String::from_utf8_lossy(mat.bytes());
        let text = text.trim_end_matches(['\r', '\n']);
        let formatted = format!("{}:{}: {}", self.rel, line, text);
        let len = formatted.len().min(bounded::OUTPUT_BYTES);

        let prev_matches = self.shared.seen_matches.fetch_add(1, Ordering::Relaxed);
        let prev_bytes = self.shared.seen_bytes.fetch_add(len, Ordering::Relaxed);
        if prev_matches >= MAX_MATCHES || prev_bytes >= bounded::OUTPUT_BYTES {
            self.shared.stop.store(true, Ordering::Relaxed);
            return Ok(false);
        }

        self.local_rows.push(MatchRow {
            rel: self.rel.to_owned(),
            line,
            formatted,
        });
        if prev_matches + 1 >= MAX_MATCHES || prev_bytes + len >= bounded::OUTPUT_BYTES {
            self.shared.stop.store(true, Ordering::Relaxed);
            return Ok(false);
        }
        Ok(true)
    }
}

impl ParallelVisitor for WorkerVisitor {
    fn visit(&mut self, entry: Result<DirEntry, ignore::Error>) -> WalkState {
        if self.shared.cancel.is_cancelled() || self.shared.stop.load(Ordering::Relaxed) {
            return WalkState::Quit;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(_) => return WalkState::Continue,
        };
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            return WalkState::Continue;
        }
        let rel = rel_path(&self.shared.base, entry.path());
        let mut sink = WorkerSink {
            shared: &self.shared,
            rel: &rel,
            local_rows: &mut self.local_rows,
        };
        if let Err(error) = bounded::search_file(
            &mut self.searcher,
            &self.shared.matcher,
            entry.path(),
            &mut sink,
            &self.shared.cancel,
        ) {
            if self.shared.cancel.is_cancelled() {
                return WalkState::Quit;
            }
            self.local_skipped += 1;
            if self.local_first_skip.is_none() {
                self.local_first_skip = Some(format!("{rel}: {error}"));
            }
        }
        if self.shared.stop.load(Ordering::Relaxed) || self.shared.cancel.is_cancelled() {
            WalkState::Quit
        } else {
            WalkState::Continue
        }
    }
}

/// Run a directory search using `WalkParallel` with `threads` workers,
/// deterministic `(rel_path, line)` output ordering, and exact byte/match caps.
pub(super) fn search_directory(
    base: &Path,
    matcher: RegexMatcher,
    include: Option<&str>,
    max_output: usize,
    cancel: CancellationToken,
    threads: usize,
) -> ToolOutput {
    let mut wb = WalkBuilder::new(base);
    wb.follow_links(true).threads(threads.max(1));
    let visited = Arc::new(ShardedVisited::new());
    let shared = Arc::new(SharedSearch {
        base: base.to_path_buf(),
        matcher,
        cancel: cancel.clone(),
        stop: AtomicBool::new(false),
        seen_matches: AtomicUsize::new(0),
        seen_bytes: AtomicUsize::new(0),
        merged: Mutex::new(MergedState::default()),
    });

    let filter_shared = Arc::clone(&shared);
    wb.filter_entry(move |e| {
        !filter_shared.cancel.is_cancelled()
            && !filter_shared.stop.load(Ordering::Relaxed)
            && visited.dir_first_visit(e)
    });
    if let Some(inc) = include {
        if let Ok(built) = ov_build(base, inc) {
            wb.overrides(built);
        }
    }

    let mut builder = WorkerBuilder {
        shared: Arc::clone(&shared),
    };
    wb.build_parallel().visit(&mut builder);

    let mut merged = shared.merged.lock().unwrap_or_else(|e| e.into_inner());
    merged
        .rows
        .sort_by(|a, b| a.rel.cmp(&b.rel).then(a.line.cmp(&b.line)));

    let mut results = Vec::with_capacity(merged.rows.len().min(MAX_MATCHES));
    let mut bytes = 0usize;
    let mut byte_truncated = false;
    let mut match_truncated = merged.rows.len() >= MAX_MATCHES;

    for row in merged.rows.drain(..) {
        if results.len() >= MAX_MATCHES {
            match_truncated = true;
            break;
        }
        let remaining = bounded::OUTPUT_BYTES.saturating_sub(bytes);
        if remaining == 0 {
            byte_truncated = true;
            break;
        }
        let mut end = row.formatted.len().min(remaining);
        while !row.formatted.is_char_boundary(end) {
            end -= 1;
        }
        if end < row.formatted.len() || row.formatted.len() >= remaining {
            byte_truncated = true;
        }
        bytes += end;
        results.push(row.formatted[..end].to_owned());
        if byte_truncated {
            break;
        }
    }

    if results.is_empty() {
        if merged.skipped_errors == 0 {
            return ToolOutput::ok("no matches");
        }
        let detail = merged.first_skip.as_deref().unwrap_or("unreadable entry");
        return ToolOutput::ok(format!(
            "no matches\n(skipped {} unreadable file(s); first: {detail})",
            merged.skipped_errors
        ));
    }

    let mut out = results.join("\n");
    if match_truncated {
        out.push_str(&format!("\n(truncated at {MAX_MATCHES} matches)"));
    }
    if byte_truncated {
        out.push_str("\n(truncated at search output byte limit)");
    }
    if merged.skipped_errors > 0 {
        let detail = merged.first_skip.as_deref().unwrap_or("unreadable entry");
        out.push_str(&format!(
            "\n(skipped {} unreadable file(s); first: {detail})",
            merged.skipped_errors
        ));
    }
    truncate_output(out, max_output)
}
