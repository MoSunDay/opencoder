//! Ripgrep-library code search.
//!
//! Built on the ripgrep engine crates (`grep-regex` + `grep-searcher`) and the
//! `ignore` walker, so the user needs no `rg` binary installed: the matching is
//! the same in-process engine, and `.gitignore` / `.ignore` / hidden files are
//! honoured exactly as ripgrep does by default.

use std::io;
use std::path::Path;

use anyhow::Result;
use async_trait::async_trait;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{Searcher, Sink, SinkMatch};
use ignore::overrides::OverrideBuilder;
use opencoder_core::{json, tool::truncate_output, Tool, ToolContext, ToolOutput};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

mod bounded;
mod parallel;

/// Maximum number of matching lines returned before the search short-circuits.
const MAX_MATCHES: usize = 1000;

pub struct SearchTool;

#[async_trait]
impl Tool for SearchTool {
    fn name(&self) -> &str {
        "search"
    }
    fn description(&self) -> &str {
        "Searches file contents for a regex and returns matching lines as `path:line: content`. \
         Respects .gitignore and .ignore by default and skips hidden/binary files. \
         Provide `include` to filter by file name (e.g. \"*.rs\"). Powered by the ripgrep engine."
    }
    fn parameters(&self) -> Value {
        let mut props = serde_json::Map::new();
        props.insert(
            "pattern".into(),
            json::prop_str("Regular expression to search for."),
        );
        props.insert(
            "path".into(),
            json::prop_str("Optional directory or file to search in (default: working directory)."),
        );
        props.insert(
            "include".into(),
            json::prop_str("Optional glob filter for file names, e.g. \"*.rs\"."),
        );
        json::object_schema(Value::Object(props), &["pattern"])
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        execute_as(input, ctx, None).await
    }
}

pub(crate) async fn execute_as(
    input: Value,
    ctx: &ToolContext,
    run_as: Option<&opencoder_core::platform::RunAsIdentity>,
) -> Result<ToolOutput> {
    let pattern = input
        .get("pattern")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if pattern.is_empty() {
        return Ok(ToolOutput::err("search requires a non-empty 'pattern'"));
    }
    let path_str = input
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let include = input
        .get("include")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let base = match &path_str {
        Some(p) => super::read::resolve(ctx, p),
        None => ctx.working_dir.clone(),
    };
    let max_output = ctx.max_output;
    // When `run_as` is active, stay on the single identity-isolated blocking
    // thread (`threads = 1`) so Linux per-thread `setfsuid`/`setfsgid` never
    // diverges across spawned walker threads.
    let threads = if run_as.is_some() {
        1
    } else {
        parallel::default_threads()
    };
    let out = bounded::run(run_as.cloned(), move |cancel| -> ToolOutput {
        let matcher = match RegexMatcherBuilder::new().build(&pattern) {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(format!("invalid regex: {e}")),
        };

        if let Err(error) = base.metadata() {
            return ToolOutput::err(format!("search {}: {error}", base.display()));
        }
        if base.is_dir() {
            if let Err(error) = std::fs::read_dir(&base) {
                return ToolOutput::err(format!("search {}: {error}", base.display()));
            }
            return parallel::search_directory(
                &base,
                matcher,
                include.as_deref(),
                max_output,
                cancel,
                threads,
            );
        }

        let mut collector = Collector {
            results: Vec::new(),
            rel: path_str
                .clone()
                .unwrap_or_else(|| base.display().to_string()),
            max: MAX_MATCHES,
            bytes: 0,
            truncated: false,
            cancel: cancel.clone(),
        };
        let mut searcher = bounded::searcher();
        if let Err(error) =
            bounded::search_file(&mut searcher, &matcher, &base, &mut collector, &cancel)
        {
            return ToolOutput::err(format!("search {}: {error}", base.display()));
        }

        if collector.results.is_empty() {
            return ToolOutput::ok("no matches");
        }
        let mut out = collector.results.join("\n");
        if collector.results.len() >= collector.max {
            out.push_str(&format!("\n(truncated at {MAX_MATCHES} matches)"));
        }
        if collector.truncated {
            out.push_str("\n(truncated at search output byte limit)");
        }
        truncate_output(out, max_output)
    })
    .await;

    Ok(out)
}

/// Build an `ignore::Override` whitelist from a single include glob. Kept
/// separate from the call site so the borrow checker is happy (the builder
/// is constructed and consumed in one expression).
fn ov_build(base: &Path, inc: &str) -> Result<ignore::overrides::Override, ignore::Error> {
    let mut ov = OverrideBuilder::new(base);
    ov.add(inc)?;
    ov.build()
}

/// Strip the search root so output paths are repo-relative.
fn rel_path(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .map(|x| x.display().to_string())
        .unwrap_or_else(|_| p.display().to_string())
}

/// `Sink` that collects `path:line: content` lines in memory.
struct Collector {
    results: Vec<String>,
    rel: String,
    max: usize,
    bytes: usize,
    truncated: bool,
    cancel: CancellationToken,
}

impl Collector {
    fn full(&self) -> bool {
        self.results.len() >= self.max || self.truncated
    }
}

impl Sink for Collector {
    type Error = io::Error;
    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, io::Error> {
        if self.cancel.is_cancelled() || self.full() {
            return Ok(false);
        }
        let line = mat.line_number().unwrap_or(0);
        let text = String::from_utf8_lossy(mat.bytes());
        let text = text.trim_end_matches(['\r', '\n']);
        let result = format!("{}:{}: {}", self.rel, line, text);
        let remaining = bounded::OUTPUT_BYTES.saturating_sub(self.bytes);
        let mut end = result.len().min(remaining);
        while !result.is_char_boundary(end) {
            end -= 1;
        }
        self.truncated = end < result.len() || result.len() >= remaining;
        self.bytes += end;
        self.results.push(result[..end].to_owned());
        Ok(!self.full())
    }
}

#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod tests;
