//! Shared line-window renderer for paged reads (`read`, `task_result`).
//!
//! Both tools present a numbered slice of a text body under one token budget,
//! with the same pagination footer and the same resume semantics: `offset` is
//! a 1-based line number, the output is capped at [`MAX_TOKENS`] estimated
//! tokens, and a `[INCOMPLETE READ]` footer names the offset to resume from.
//! Extracted verbatim from `read.rs` so the two tools cannot drift.

use opencoder_llm::estimate as estimate_tokens;

/// Maximum estimated tokens allowed in one rendered window.
pub(crate) const MAX_TOKENS: usize = 5000;

/// Expand tab characters to spaces, advancing to the next 8-column tab stop.
/// ratatui counts a tab as 0 columns but a terminal expands it to the next
/// multiple of 8, which shifted file content past the line-number gutter on
/// macOS. Expanding here keeps the gutter visually aligned with content.
pub(crate) fn expand_tabs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0usize;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = 8 - (col % 8);
            out.extend(std::iter::repeat_n(' ', spaces));
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

/// What one render decided, for callers that surface pagination metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowMeta {
    /// Total lines in the source body.
    pub total_lines: usize,
    /// 0-based index of the first rendered line (requested offset clamped).
    pub start: usize,
    /// Number of lines actually rendered.
    pub lines_read: usize,
    /// The token budget stopped the window before the requested end, or a
    /// line was dropped because it alone exceeded the budget.
    pub token_capped: bool,
    /// The first line at the requested offset alone exceeded the budget and
    /// was skipped so the next read makes progress.
    pub skipped: bool,
}

/// Render `lines[offset-1 ..][..limit]` exactly like `read` always has: 5-wide
/// line numbers, tab expansion, a hard token budget with the oversized-first-
/// line escape hatch, the `[INCOMPLETE READ]` resume footer, and the
/// `--- metadata ---` block. Pure: no IO, no clock.
pub(crate) fn render_line_window(
    lines: &[&str],
    offset: usize,
    limit: usize,
) -> (String, WindowMeta) {
    let total_lines = lines.len();
    let start = (offset.saturating_sub(1)).min(total_lines);
    let requested_end = (start + limit).min(total_lines);

    let mut out = String::new();
    let mut actual_end = start;
    for (i, line) in lines[start..requested_end].iter().enumerate() {
        let candidate = format!("{:>5}: {}\n", start + i + 1, expand_tabs(line));
        let mut trial = out.clone();
        trial.push_str(&candidate);
        if estimate_tokens(&trial) > MAX_TOKENS {
            break;
        }
        out = trial;
        actual_end = start + i + 1;
    }

    // Edge case: the very first line at the requested offset exceeded the
    // token budget on its own, so the loop broke at i==0 before `actual_end`
    // was advanced. Left as-is, `lines_read` would be 0 and the truncation
    // notice would tell the model to re-read at the SAME offset
    // (`actual_end + 1 == start + 1 == offset`) — an infinite retry loop.
    // Skip the oversized line so the next read makes progress.
    let skipped = actual_end == start && start < requested_end;
    if skipped {
        actual_end = start + 1;
    }

    let lines_read = actual_end - start;
    // A dropped line is an incomplete read even when it was the window's
    // LAST line (`actual_end == requested_end` after the skip): without the
    // fold that case produced no `[INCOMPLETE READ]` footer at all and the
    // caller took the window for complete.
    let token_capped = actual_end < requested_end || skipped;

    if out.is_empty() {
        out.push_str("(empty)\n");
    }

    out.push('\n');
    if token_capped {
        let next = actual_end + 1;
        if skipped && next > total_lines {
            out.push_str(&format!(
                "[INCOMPLETE READ] line {} exceeded the token limit and was skipped; it was the last line, nothing follows to re-read.\n",
                start + 1
            ));
        } else if skipped {
            out.push_str(&format!(
                "[INCOMPLETE READ] line {} exceeded the token limit and was skipped; re-read with offset={} to continue.\n",
                start + 1, next
            ));
        } else {
            out.push_str(&format!(
                "[INCOMPLETE READ] output truncated at token limit; re-read with offset={} to continue.\n",
                next
            ));
        }
    }
    out.push_str("--- metadata ---\n");
    out.push_str(&format!("total_lines: {}\n", total_lines));
    out.push_str(&format!("offset: {}\n", start + 1));
    out.push_str(&format!("lines_read: {}\n", lines_read));

    (
        out,
        WindowMeta {
            total_lines,
            start,
            lines_read,
            token_capped,
            skipped,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_numbers_are_one_based_and_stable() {
        let lines: Vec<&str> = (1..=5)
            .map(|i| Box::leak(format!("l{i}").into_boxed_str()) as &str)
            .collect();
        let (out, meta) = render_line_window(&lines, 2, 2);
        assert!(out.contains("    2: l2"));
        assert!(out.contains("    3: l3"));
        assert!(!out.contains("    4:"));
        assert_eq!(meta.lines_read, 2);
        assert_eq!(meta.total_lines, 5);
        assert!(!meta.skipped, "a line-limit stop drops nothing");
        assert!(!meta.token_capped);
        assert!(out.contains("offset: 2"));
        assert!(
            !out.contains("[INCOMPLETE READ]"),
            "line-limit stop is not token-capped"
        );
    }

    #[test]
    fn empty_window_renders_placeholder() {
        let (out, meta) = render_line_window(&[], 1, 200);
        assert!(out.starts_with("(empty)"));
        assert_eq!(meta.lines_read, 0);
        assert_eq!(meta.total_lines, 0);
    }

    #[test]
    fn oversized_first_line_reports_skip_offset() {
        // One gigantic line: the budget trips before any line is committed,
        // the escape hatch skips it and the footer names the NEXT offset.
        let big = Box::leak("x".repeat(20_000).into_boxed_str()) as &str;
        let lines = [big, "small"];
        let (out, meta) = render_line_window(&lines, 1, 10);
        assert!(meta.skipped);
        assert!(meta.token_capped);
        assert!(out.contains("line 1 exceeded the token limit"));
        assert!(out.contains("re-read with offset=2"));
    }

    /// The oversized line is the source's LAST line: after the skip
    /// `actual_end == requested_end`, so without the `skipped` fold the
    /// window would carry no `[INCOMPLETE READ]` footer at all and the
    /// caller would take a read that dropped a line for complete.
    #[test]
    fn oversized_last_line_still_signals_incomplete_read() {
        let big = Box::leak("x".repeat(20_000).into_boxed_str()) as &str;
        let lines = ["small", big];
        let (out, meta) = render_line_window(&lines, 2, 200);
        assert!(meta.skipped);
        assert!(meta.token_capped, "a dropped line is an incomplete read");
        assert!(
            out.contains(
                "line 2 exceeded the token limit and was skipped; it was the last line, \
                 nothing follows to re-read."
            ),
            "{out}"
        );
        assert!(!out.contains("re-read with offset="), "{out}");
        assert!(
            !out.contains("    2: x"),
            "the oversized line is not rendered"
        );
    }

    /// The oversized line closes a LIMIT-bounded window (more lines follow
    /// in the source): the resume footer must still name the next offset.
    #[test]
    fn oversized_last_line_of_a_limited_window_names_the_resume_offset() {
        let big = Box::leak("x".repeat(20_000).into_boxed_str()) as &str;
        let lines = ["small", big, "after"];
        let (out, meta) = render_line_window(&lines, 2, 1);
        assert!(meta.skipped);
        assert!(meta.token_capped);
        assert_eq!(meta.total_lines, 3);
        assert!(out.contains("re-read with offset=3 to continue"), "{out}");
        assert!(!out.contains("nothing follows to re-read"), "{out}");
    }
}
