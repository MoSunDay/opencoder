use std::borrow::Cow;

use serde_json::Value;

/// Hard cap on unterminated bytes buffered by [`SseDecoder`]. The idle
/// watchdog only resets on decoded data frames, so a degenerate/malicious
/// upstream streaming terminator-less bytes would otherwise grow the pending
/// buffer without bound until the node OOMs.
pub const MAX_PENDING_BYTES: usize = 64 * 1024 * 1024;

/// Maximum buffer capacity retained after draining to idle so multi-MB frames
/// never pin large heap allocations permanently.
const IDLE_RETAIN_CAP: usize = 64 * 1024;

/// A single unterminated frame grew past the decoder's pending-byte cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseOverflow {
    pub limit: usize,
}

impl std::fmt::Display for SseOverflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SSE frame exceeded {} bytes without a terminator",
            self.limit
        )
    }
}

impl std::error::Error for SseOverflow {}

/// O(N) incremental SSE frame decoder.
///
/// Maintains three monotonic cursors over `buf`:
/// - `read_pos`: logical start of unconsumed bytes (avoids per-frame `memmove`).
/// - `utf8_valid_end`: end of the prefix `[read_pos..utf8_valid_end]` already
///   verified as valid UTF-8, so each new chunk only validates newly appended bytes.
/// - `scan_pos`: end of the prefix already scanned for frame terminators;
///   resuming at `scan_pos.saturating_sub(3)` covers cross-chunk `\r\n\r\n`
///   without re-scanning earlier megabytes of an incomplete frame.
pub struct SseDecoder {
    buf: Vec<u8>,
    read_pos: usize,
    utf8_valid_end: usize,
    scan_pos: usize,
    limit: usize,
}

impl Default for SseDecoder {
    fn default() -> Self {
        SseDecoder::new()
    }
}

impl SseDecoder {
    pub fn new() -> Self {
        SseDecoder::with_limit(MAX_PENDING_BYTES)
    }

    /// Build a decoder with a custom cap on unterminated pending bytes.
    pub fn with_limit(limit: usize) -> Self {
        SseDecoder {
            buf: Vec::new(),
            read_pos: 0,
            utf8_valid_end: 0,
            scan_pos: 0,
            limit,
        }
    }

    /// Buffer `chunk` for frame decoding. Returns [`SseOverflow`] — leaving
    /// the buffer untouched — when the pending bytes would exceed the cap, so
    /// the caller can terminate the stream instead of letting a
    /// terminator-less upstream grow memory without bound.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), SseOverflow> {
        let pending = self.buf.len() - self.read_pos;
        if pending + chunk.len() > self.limit {
            return Err(SseOverflow { limit: self.limit });
        }
        if self.read_pos > 0 && self.buf.len() + chunk.len() > self.buf.capacity() {
            self.compact();
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    pub fn drain(&mut self) -> Vec<String> {
        // 1. Incrementally validate newly appended UTF-8 bytes and strip any
        //    leading invalid UTF-8 bytes so decoding never stalls (Bug 7).
        loop {
            if self.utf8_valid_end >= self.buf.len() {
                break;
            }
            match std::str::from_utf8(&self.buf[self.utf8_valid_end..]) {
                Ok(_) => {
                    self.utf8_valid_end = self.buf.len();
                    break;
                }
                Err(e) if e.valid_up_to() > 0 => {
                    self.utf8_valid_end += e.valid_up_to();
                    break;
                }
                Err(e) => {
                    // Only strip genuinely invalid bytes when they sit at the
                    // logical front (`read_pos == utf8_valid_end`); incomplete
                    // trailing multi-byte sequences (`error_len == None`) or
                    // bytes behind a valid prefix stay pending.
                    if self.utf8_valid_end == self.read_pos {
                        if let Some(n) = e.error_len() {
                            let drop_n = n.min(self.buf.len() - self.read_pos);
                            self.read_pos += drop_n;
                            self.utf8_valid_end = self.read_pos;
                            self.scan_pos = self.read_pos;
                            continue;
                        }
                    }
                    break;
                }
            }
        }

        if self.utf8_valid_end == self.read_pos {
            self.maybe_compact();
            return Vec::new();
        }

        // 2. Split frames on the RAW validated prefix (Bug 8): normalizing CR up
        //    front would turn a `\r` pairing with the next chunk's `\n` into a
        //    premature boundary. Resume scanning at `scan_pos - 3` so cross-chunk
        //    `\r\n\r\n` is always detected in O(new_bytes).
        let mut out = Vec::new();
        let mut search_from = self.scan_pos.saturating_sub(3).max(self.read_pos);
        while search_from < self.utf8_valid_end {
            if let Some((rel_start, len)) =
                find_frame_terminator(&self.buf[search_from..self.utf8_valid_end])
            {
                let frame_body_end = search_from + rel_start;
                let frame_end = frame_body_end + len;
                out.extend(parse_data_frame(&self.buf[self.read_pos..frame_body_end]));
                self.read_pos = frame_end;
                self.scan_pos = frame_end;
                search_from = frame_end;
            } else {
                self.scan_pos = self.utf8_valid_end;
                break;
            }
        }

        self.maybe_compact();
        out
    }

    pub fn flush_remaining(&mut self) -> Vec<String> {
        let slice = &self.buf[self.read_pos..];
        let out = parse_data_frame(slice);
        self.reset_empty();
        out
    }

    fn compact(&mut self) {
        if self.read_pos == 0 {
            return;
        }
        let remaining = self.buf.len() - self.read_pos;
        if remaining == 0 {
            self.reset_empty();
            return;
        }
        self.buf.copy_within(self.read_pos.., 0);
        self.buf.truncate(remaining);
        self.utf8_valid_end -= self.read_pos;
        self.scan_pos -= self.read_pos;
        self.read_pos = 0;
    }

    fn maybe_compact(&mut self) {
        if self.read_pos == self.buf.len() {
            self.reset_empty();
        } else if self.read_pos >= IDLE_RETAIN_CAP && self.read_pos * 2 >= self.buf.len() {
            self.compact();
        }
    }

    fn reset_empty(&mut self) {
        self.buf.clear();
        self.read_pos = 0;
        self.utf8_valid_end = 0;
        self.scan_pos = 0;
        if self.buf.capacity() > IDLE_RETAIN_CAP {
            self.buf.shrink_to(IDLE_RETAIN_CAP);
        }
    }
}

/// Earliest SSE frame terminator in `bytes` as `(offset, len)` in a single
/// SIMD-accelerated pass (`memchr2`). On equal offsets the longest terminator
/// wins (`\r\n\r\n`, `\n\r\n`, `\n\n`, `\r\r`, `\n\r`).
fn find_frame_terminator(bytes: &[u8]) -> Option<(usize, usize)> {
    for pos in memchr::memchr2_iter(b'\n', b'\r', bytes) {
        let rest = &bytes[pos..];
        if rest[0] == b'\r' {
            if rest.starts_with(b"\r\n\r\n") {
                return Some((pos, 4));
            }
            if rest.starts_with(b"\r\r") {
                return Some((pos, 2));
            }
        } else {
            if rest.starts_with(b"\n\r\n") {
                return Some((pos, 3));
            }
            if rest.starts_with(b"\n\n") || rest.starts_with(b"\n\r") {
                return Some((pos, 2));
            }
        }
    }
    None
}

/// Normalize ONE raw frame's line endings and extract its `data:` payload.
/// Fast-paths LF-only valid UTF-8 frames without intermediate CR-replace copies.
fn parse_data_frame(raw: &[u8]) -> Vec<String> {
    let text: Cow<'_, str> = match std::str::from_utf8(raw) {
        Ok(valid) => Cow::Borrowed(valid),
        Err(_) => String::from_utf8_lossy(raw),
    };
    let normalized: Cow<'_, str> = if memchr::memchr(b'\r', text.as_bytes()).is_none() {
        text
    } else {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    };
    let mut data_parts: Vec<&str> = Vec::new();
    for line in normalized.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            data_parts.push(rest.trim());
        }
    }
    if data_parts.is_empty() {
        return Vec::new();
    }
    let joined = if data_parts.len() == 1 {
        data_parts[0].to_owned()
    } else {
        data_parts.join("\n")
    };
    if joined.is_empty() || joined == "[DONE]" {
        Vec::new()
    } else {
        vec![joined]
    }
}

pub fn parse_chunk(data: &str) -> Option<Value> {
    serde_json::from_str::<Value>(data).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_splits_on_double_newline() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":1}\n\ndata:{\"a\":2}\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}", "{\"a\":2}"]);
    }

    #[test]
    fn drain_skips_done_marker() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":1}\n\ndata:[DONE]\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}"]);
    }

    #[test]
    fn drain_trims_crlf_line_endings() {
        let mut dec = SseDecoder::new();
        // \r before \n\n separator — the \r must not break frame detection
        dec.push(b"data:{\"a\":1}\r\n\ndata:{\"a\":2}\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}", "{\"a\":2}"]);
    }

    #[test]
    fn drain_concatenates_multi_line_data_per_spec() {
        // Per the SSE spec, multiple `data:` fields within ONE event frame are
        // joined with `\n` and dispatched as a single event (not separate
        // outputs).
        let mut dec = SseDecoder::new();
        dec.push(b"data:line1\ndata:line2\ndata:line3\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["line1\nline2\nline3"]);
    }

    #[test]
    fn drain_concatenates_multi_line_data_across_frames() {
        // Each frame is independent: a frame with multiple data lines yields
        // one joined event; a frame with one data line yields one event.
        let mut dec = SseDecoder::new();
        dec.push(b"data:a\ndata:b\n\ndata:c\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["a\nb", "c"]);
    }

    #[test]
    fn drain_concatenation_with_space_after_colon() {
        // The single leading space after `data:` is stripped per spec; the
        // join uses `\n`.
        let mut dec = SseDecoder::new();
        dec.push(b"data: hello\ndata: world\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["hello\nworld"]);
    }

    #[test]
    fn drain_holds_partial_until_complete() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":1}").unwrap();
        assert!(dec.drain().is_empty());
        dec.push(b"\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["{\"a\":1}"]);
    }

    #[test]
    fn flush_remaining_emits_without_terminator() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":99}").unwrap();
        assert!(dec.drain().is_empty());
        let out = dec.flush_remaining();
        assert_eq!(out, vec!["{\"a\":99}"]);
    }

    #[test]
    fn flush_remaining_concatenates_multi_line_data() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:a\ndata:b\ndata:c").unwrap();
        let out = dec.flush_remaining();
        assert_eq!(out, vec!["a\nb\nc"]);
    }

    #[test]
    fn parse_chunk_extracts_json() {
        let v = parse_chunk("{\"role\":\"assistant\",\"content\":\"hi\"}").unwrap();
        assert_eq!(v["role"], "assistant");
        assert_eq!(v["content"], "hi");
    }

    #[test]
    fn drain_handles_split_utf8_across_chunks() {
        let mut dec = SseDecoder::new();
        // "héllo" = h + \xc3\xa9 + llo, split the é across two pushes
        dec.push(b"data:h\xc3").unwrap();
        assert!(dec.drain().is_empty()); // incomplete char, wait
        dec.push(b"\xa9llo\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["héllo"]);
    }

    #[test]
    fn drain_frames_on_crlf_crlf_separator() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":1}\r\n\r\ndata:{\"a\":2}\r\n\r\n")
            .unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}", "{\"a\":2}"]);
    }

    #[test]
    fn drain_handles_entirely_incomplete_utf8_chunk() {
        let mut dec = SseDecoder::new();
        // A single continuation byte — not valid UTF-8 on its own
        dec.push(b"\xc3").unwrap();
        assert!(
            dec.drain().is_empty(),
            "incomplete UTF-8 should yield no frames"
        );
        // Now complete it
        dec.push(b"\xa9\n\n").unwrap();
        // \xc3\xa9 = é, but there's no data: prefix so nothing is extracted —
        // verify the buffer doesn't panic or corrupt
        assert!(dec.drain().is_empty());
    }

    #[test]
    fn drain_skips_invalid_leading_byte() {
        // Regression: an invalid byte at the head of the buffer used to make
        // `drain` return an empty `Vec` WITHOUT advancing, stalling the
        // decoder so every subsequent valid SSE frame was lost. The decoder
        // must instead drop the offending byte span and recover the valid
        // frame that follows.
        let mut dec = SseDecoder::new();
        // 0xFF is never a valid UTF-8 leading/continuation byte; it must be
        // skipped, leaving the valid `data: hello\n\n` frame to be decoded.
        dec.push(b"\xffdata: hello\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["hello"], "valid frame after bad byte must decode");
        // The bad byte is consumed (not retained), so the buffer is empty.
        assert!(dec.drain().is_empty(), "no stale bytes should remain");
    }

    #[test]
    fn drain_skips_run_of_invalid_leading_bytes() {
        // A contiguous run of invalid bytes at the head must all be skipped
        // before the valid frame decodes.
        let mut dec = SseDecoder::new();
        dec.push(b"\xff\xfe\xfddata: ok\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["ok"]);
        assert!(dec.drain().is_empty());
    }

    #[test]
    fn drain_handles_mixed_crlf_and_lf_separators() {
        let mut dec = SseDecoder::new();
        dec.push(b"data:{\"a\":1}\r\n\r\ndata:{\"a\":2}\n\ndata:{\"a\":3}\r\n\r\n")
            .unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}", "{\"a\":2}", "{\"a\":3}"]);
    }

    #[test]
    fn drain_handles_split_at_frame_boundary() {
        let mut dec = SseDecoder::new();
        // Split right after the first \n of the \n\n separator
        dec.push(b"data:{\"a\":1}\n").unwrap();
        assert!(dec.drain().is_empty());
        dec.push(b"\ndata:{\"a\":2}\n\n").unwrap();
        let out = dec.drain();
        assert_eq!(out, vec!["{\"a\":1}", "{\"a\":2}"]);
    }

    #[test]
    fn drain_keeps_cr_pending_across_chunks() {
        // Bug 8: a chunk ending in `\r` must stay raw until the next chunk
        // arrives — the `\r` pairs with the following `\n` as ONE line
        // ending, so both data lines belong to a single event.
        let mut dec = SseDecoder::new();
        dec.push(b"data:A\r").unwrap();
        assert!(
            dec.drain().is_empty(),
            "lone trailing CR must hold the frame"
        );
        dec.push(b"\ndata:B\r\n\r\n").unwrap();
        assert_eq!(dec.drain(), vec!["A\nB"]);
    }

    #[test]
    fn drain_splits_on_bare_cr_boundary_across_chunks() {
        // A bare `\r` ends a line per spec, so `\r\r` is a frame boundary
        // even when the two CRs arrive in different chunks.
        let mut dec = SseDecoder::new();
        dec.push(b"data:A\r").unwrap();
        assert!(dec.drain().is_empty());
        dec.push(b"\rdata:B\r\r").unwrap();
        assert_eq!(dec.drain(), vec!["A", "B"]);
    }

    #[test]
    fn drain_splits_on_lf_line_plus_cr_empty_line_across_chunks() {
        // The `\n` ending "data:A" and the `\r` ending the empty line arrive
        // in different chunks; per the SSE line-ending rules that pair is a
        // frame boundary, so the events stay separate instead of merging.
        let mut dec = SseDecoder::new();
        dec.push(b"data:A\n").unwrap();
        assert!(dec.drain().is_empty());
        dec.push(b"\rdata:B\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["A", "B"]);
    }

    #[test]
    fn drain_prefers_longest_terminator_at_same_offset() {
        // `\r\n\r\n` must not be split into `\n\r\n` at offset+1: the frame
        // ends once, after the full four-byte terminator.
        let mut dec = SseDecoder::new();
        dec.push(b"data:A\r\n\r\ndata:B\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["A", "B"]);
    }

    #[test]
    fn unterminated_bytes_over_limit_error_out() {
        // 512 pending + 600 incoming > 1024 cap: the second push errors out
        // with the configured limit instead of growing the buffer.
        let mut dec = SseDecoder::with_limit(1024);
        let first = format!("data:{}\n", "x".repeat(506));
        assert_eq!(first.len(), 512);
        dec.push(first.as_bytes()).unwrap();
        let second = "y".repeat(600);
        assert_eq!(
            dec.push(second.as_bytes()),
            Err(SseOverflow { limit: 1024 })
        );
    }

    #[test]
    fn frames_under_limit_still_drain() {
        // A complete frame larger than 700 bytes drains normally, and the
        // drain resets the buffer so subsequent pushes keep working.
        let mut dec = SseDecoder::with_limit(1024);
        let frame = format!("data:{}\n\n", "x".repeat(800));
        assert!(frame.len() > 700);
        dec.push(frame.as_bytes()).unwrap();
        assert_eq!(dec.drain(), vec!["x".repeat(800)]);
        dec.push(b"data:tail\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["tail"]);
    }

    #[test]
    fn boundary_exact_limit_accepted() {
        // buf.len() + chunk.len() == limit exactly is accepted; only
        // strictly exceeding the cap errors out.
        let mut dec = SseDecoder::with_limit(16);
        dec.push(&[b'a'; 10]).unwrap();
        dec.push(&[b'b'; 6]).unwrap();
    }

    #[test]
    fn default_decoder_uses_max_pending_bytes() {
        // Cheap smoke check: the default cap is the 64 MiB constant (stored,
        // never allocated here) and small chunks still decode.
        let dec = SseDecoder::new();
        assert_eq!(dec.limit, MAX_PENDING_BYTES);
        let mut dec = SseDecoder::new();
        dec.push(b"data:x\n\n").unwrap();
        assert_eq!(dec.drain(), vec!["x"]);
    }
}
