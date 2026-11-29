//! Log-line parsing for the TUI startup/exit timing e2e
//! (`tui_startup_exit_timing_e2e.rs`): strip the ANSI SGR colour codes the
//! tracing file sink writes and read the n-th `first frame in Xms` metric.
//! Lives in a same-name directory only because the main file would otherwise
//! exceed the 400-line cap (rules/03); no behaviour lives here beyond pure
//! string parsing.

/// Pure: drop every CSI sequence from `line`, keeping all other characters.
/// A CSI sequence is `ESC [ <parameter bytes 0x30..=0x3F>* <intermediate
/// bytes 0x20..=0x2F>* <final byte 0x40..=0x7E>` — the tracing fmt layer
/// writes the file sink *with* ANSI SGR colour codes (it never disables
/// them), so a real `tui.log` line reads `ESC[2m<ts>ESC[0m ESC[32m INFOESC[0m
/// first frame in 72ms`: the colour reset sits between `INFO` and the text.
/// A bare `ESC` that does not open a CSI is kept as-is.
fn strip_ansi_sgr(line: &str) -> String {
    let mut chars = line.chars().peekable();
    let mut out = String::with_capacity(line.len());
    while let Some(c) = chars.next() {
        if c != '\x1b' || chars.peek() != Some(&'[') {
            out.push(c);
            continue;
        }
        chars.next(); // `[`
        while chars.peek().is_some_and(|b| ('\x30'..='\x3f').contains(b)) {
            chars.next();
        }
        while chars.peek().is_some_and(|b| ('\x20'..='\x2f').contains(b)) {
            chars.next();
        }
        if chars.peek().is_some_and(|b| ('\x40'..='\x7e').contains(b)) {
            chars.next();
        }
    }
    out
}

/// Pure: `... INFO first frame in 123ms` → `123`. The file sink carries ANSI
/// SGR colour codes, so the line is stripped first; the warn twin
/// (`... exceeds ...ms budget`) carries a different level token and is skipped
/// so a slow frame is still counted exactly once.
fn parse_first_frame_line(line: &str) -> Option<u64> {
    let plain = strip_ansi_sgr(line);
    let rest = plain.split("INFO first frame in ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The n-th (0-based) `first frame` metric in the shared log — one per TUI
/// process that reached a frame. `None` until that many lines exist.
pub(super) fn nth_first_frame_ms(log: &str, nth: usize) -> Option<u64> {
    log.lines().filter_map(parse_first_frame_line).nth(nth)
}

mod tests {
    use super::{nth_first_frame_ms, parse_first_frame_line, strip_ansi_sgr};

    #[test]
    fn parses_the_info_line_and_skips_the_warn_twin() {
        // Both lines as the tracing fmt layer writes them to the file sink.
        let line =
            "\x1b[2m2026-11-29T10:00:00.000000Z\x1b[0m \x1b[32m INFO\x1b[0m first frame in 123ms";
        assert_eq!(parse_first_frame_line(line), Some(123));
        let warn = "\x1b[2m2026-11-29T10:00:00.000000Z\x1b[0m \x1b[33m WARN\x1b[0m first frame in 1500ms exceeds 1000ms budget";
        assert_eq!(parse_first_frame_line(warn), None);
        assert_eq!(parse_first_frame_line("INFO bootstrap stages"), None);
    }

    #[test]
    fn parses_a_colourised_line_from_the_file_sink() {
        let line =
            "\x1b[2m2026-11-29T14:12:51.436323Z\x1b[0m \x1b[32m INFO\x1b[0m first frame in 72ms";
        assert_eq!(parse_first_frame_line(line), Some(72));
    }

    #[test]
    fn strip_ansi_sgr_keeps_text_and_drops_sequences() {
        assert_eq!(strip_ansi_sgr("a\x1b[32mb\x1b[0mc"), "abc");
        assert_eq!(strip_ansi_sgr("\x1b[2Jplain"), "plain");
        assert_eq!(strip_ansi_sgr("plain INFO line"), "plain INFO line");
        // A bare ESC that does not open a CSI is not a sequence: kept.
        assert_eq!(strip_ansi_sgr("a\x1bb"), "a\x1bb");
    }

    #[test]
    fn nth_metric_counts_one_line_per_process() {
        let log = "INFO first frame in 10ms\nWARN other\nINFO first frame in 20ms\n";
        assert_eq!(nth_first_frame_ms(log, 0), Some(10));
        assert_eq!(nth_first_frame_ms(log, 1), Some(20));
        assert_eq!(nth_first_frame_ms(log, 2), None);
    }
}
