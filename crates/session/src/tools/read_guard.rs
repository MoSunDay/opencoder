//! Bounded SIMD-accelerated streaming file reader for [`super::read`].
//!
//! Guards against non-regular files (directories, FIFOs, sockets, devices) and
//! unbounded heap allocations when reading large files:
//! - Lines before `offset` are skipped in-place inside a 64 KiB `BufReader`
//!   using `memchr::memchr_iter` SIMD newline scanning (zero heap allocation).
//! - Only lines inside `[offset, offset + limit)` are decoded as UTF-8, with
//!   each individual line capped to `MAX_LINE_RETAIN_BYTES`.
//! - Files up to `MAX_EXACT_COUNT_BYTES` (64 MiB) count remaining lines with
//!   exact SIMD byte scanning (zero heap allocation). Files exceeding 64 MiB
//!   estimate `total_lines` from a bounded 1 MiB SIMD sample so multi-hundred-MB
//!   and multi-GB logs return in a few milliseconds under `< 2 MB` RAM.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use super::line_window::{render_window_slice, MAX_TOKENS};

/// Internal streaming buffer size (64 KiB).
const IO_BUF_BYTES: usize = 64 * 1024;

/// Maximum bytes retained for a single line inside the requested window.
const MAX_LINE_RETAIN_BYTES: usize = (MAX_TOKENS * 4) + 4096;

/// Files up to 64 MiB receive an exact SIMD line count; larger files use a
/// bounded 1 MiB SIMD sample to estimate `total_lines` without scanning GBs.
pub(crate) const MAX_EXACT_COUNT_BYTES: u64 = 64 * 1024 * 1024;
const OVERSIZE_SAMPLE_BYTES: u64 = 1024 * 1024;

/// Skip up to `count` newline-delimited lines using SIMD `memchr_iter` with
/// zero heap allocations. Returns `(lines_skipped, bytes_consumed)`.
fn skip_lines_simd<R: BufRead>(reader: &mut R, count: usize) -> io::Result<(usize, u64)> {
    let mut skipped = 0usize;
    let mut bytes_consumed = 0u64;
    let mut saw_unterminated = false;

    while skipped < count {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if saw_unterminated {
                skipped += 1;
            }
            return Ok((skipped, bytes_consumed));
        }
        let need = count - skipped;
        let mut found = 0usize;
        let mut cut = 0usize;
        for pos in memchr::memchr_iter(b'\n', available) {
            found += 1;
            cut = pos + 1;
            if found == need {
                break;
            }
        }
        if found == need {
            reader.consume(cut);
            bytes_consumed += cut as u64;
            skipped += found;
            return Ok((skipped, bytes_consumed));
        }
        let len = available.len();
        saw_unterminated = available[len - 1] != b'\n';
        reader.consume(len);
        bytes_consumed += len as u64;
        skipped += found;
    }
    Ok((skipped, bytes_consumed))
}

/// Read a single `\n`-delimited line into `dst` using SIMD `memchr`, capping
/// retained bytes to `max_retain`. Returns `Ok(None)` at EOF, or
/// `Ok(Some((truncated, bytes_consumed)))`.
fn read_line_capped<R: BufRead>(
    reader: &mut R,
    dst: &mut Vec<u8>,
    max_retain: usize,
) -> io::Result<Option<(bool, u64)>> {
    dst.clear();
    let mut read_any = false;
    let mut truncated = false;
    let mut consumed = 0u64;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(read_any.then_some((truncated, consumed)));
        }
        read_any = true;
        if let Some(pos) = memchr::memchr(b'\n', available) {
            let take = pos + 1;
            if !truncated {
                let remain = max_retain.saturating_sub(dst.len());
                if take <= remain {
                    dst.extend_from_slice(&available[..take]);
                } else {
                    dst.extend_from_slice(&available[..remain]);
                    truncated = true;
                }
            }
            reader.consume(take);
            consumed += take as u64;
            return Ok(Some((truncated, consumed)));
        }
        let len = available.len();
        if !truncated {
            let remain = max_retain.saturating_sub(dst.len());
            if len <= remain {
                dst.extend_from_slice(available);
            } else {
                dst.extend_from_slice(&available[..remain]);
                truncated = true;
            }
        }
        reader.consume(len);
        consumed += len as u64;
    }
}

/// Count remaining lines from `reader` using SIMD `memchr_iter` up to
/// `max_bytes` using a fixed 64 KiB buffer. Returns `(lines_counted, bytes_scanned, hit_eof)`.
fn count_remaining_lines_simd<R: Read>(
    reader: &mut R,
    max_bytes: u64,
) -> io::Result<(usize, u64, bool)> {
    let mut buf = [0u8; IO_BUF_BYTES];
    let mut lines = 0usize;
    let mut scanned = 0u64;
    let mut last_byte: Option<u8> = None;
    let mut hit_eof = false;

    loop {
        if scanned >= max_bytes {
            break;
        }
        let to_read = (max_bytes - scanned).min(buf.len() as u64) as usize;
        let n = reader.read(&mut buf[..to_read])?;
        if n == 0 {
            hit_eof = true;
            break;
        }
        scanned += n as u64;
        lines += memchr::memchr_iter(b'\n', &buf[..n]).count();
        last_byte = Some(buf[n - 1]);
    }
    if hit_eof {
        if let Some(b) = last_byte {
            if b != b'\n' {
                lines += 1;
            }
        }
    }
    Ok((lines, scanned, hit_eof))
}

fn strip_line_ending(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.strip_suffix(b"\r").unwrap_or(bytes)
}

/// Validate that `path` is a regular file (pre-checking metadata before `open`
/// so FIFOs never block) and render `[offset, offset + limit)` with bounded RAM.
pub(crate) fn read_bounded_window(
    path: &Path,
    offset: usize,
    limit: usize,
) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("read {}: not a regular file", path.display()));
    }
    let file = File::open(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let fmeta = file
        .metadata()
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if !fmeta.is_file() {
        return Err(format!("read {}: not a regular file", path.display()));
    }
    let file_len = fmeta.len();

    let mut reader = BufReader::with_capacity(IO_BUF_BYTES, file);
    let target_start = offset.saturating_sub(1);

    let (mut line_idx, mut bytes_read) = skip_lines_simd(&mut reader, target_start)
        .map_err(|e| format!("read {}: {e}", path.display()))?;

    let mut raw_line = Vec::with_capacity(1024);
    let mut window: Vec<String> = Vec::with_capacity(limit.min(1024));
    while window.len() < limit {
        match read_line_capped(&mut reader, &mut raw_line, MAX_LINE_RETAIN_BYTES) {
            Ok(None) => break,
            Ok(Some((truncated, consumed))) => {
                bytes_read += consumed;
                let slice = strip_line_ending(&raw_line);
                let text = if truncated {
                    let valid_up_to = match std::str::from_utf8(slice) {
                        Ok(_) => slice.len(),
                        Err(err) if err.error_len().is_none() => err.valid_up_to(),
                        Err(err) => {
                            return Err(format!(
                                "read {}: stream did not contain valid UTF-8 ({err})",
                                path.display()
                            ));
                        }
                    };
                    std::str::from_utf8(&slice[..valid_up_to])
                        .unwrap_or("")
                        .to_owned()
                } else {
                    std::str::from_utf8(slice)
                        .map_err(|e| {
                            format!(
                                "read {}: stream did not contain valid UTF-8 ({e})",
                                path.display()
                            )
                        })?
                        .to_owned()
                };
                window.push(text);
                line_idx += 1;
            }
            Err(e) => return Err(format!("read {}: {e}", path.display())),
        }
    }

    let remaining_bytes = file_len.saturating_sub(bytes_read);
    let total_lines = if file_len <= MAX_EXACT_COUNT_BYTES {
        let (remaining, _, _) = count_remaining_lines_simd(&mut reader, MAX_EXACT_COUNT_BYTES)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        line_idx + remaining
    } else if remaining_bytes == 0 {
        line_idx
    } else {
        // Bounded 1 MiB SIMD sample for >64 MiB files to estimate total_lines in <1ms.
        let (sample_lines, sample_bytes, hit_eof) =
            count_remaining_lines_simd(&mut reader, OVERSIZE_SAMPLE_BYTES)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
        if hit_eof {
            line_idx + sample_lines
        } else {
            let total_sampled_bytes = bytes_read + sample_bytes;
            let total_sampled_lines = line_idx + sample_lines;
            let est = if total_sampled_bytes > 0 && total_sampled_lines > 0 {
                ((file_len as f64) * (total_sampled_lines as f64) / (total_sampled_bytes as f64))
                    .round() as usize
            } else {
                line_idx + sample_lines
            };
            est.max(line_idx + sample_lines)
        }
    };

    let start = target_start.min(total_lines);
    let requested_end = (start + window.len()).min(total_lines);
    let refs: Vec<&str> = window.iter().map(String::as_str).collect();
    Ok(render_window_slice(&refs, start, requested_end, total_lines).0)
}
