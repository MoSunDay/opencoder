//! Cross-chunk boundary property tests (1-byte, random chunking, invalid UTF-8
//! interspersed, split `\r`+`\n`, split multi-byte UTF-8) and 8 MB / 1 KiB-chunk
//! O(N) vs legacy O(N^2) benchmark for `opencoder_llm::sse::SseDecoder`.

use std::time::Instant;

use opencoder_llm::sse::SseDecoder;
use serde_json::json;

/// Exact legacy O(N^2) decoder preserved locally only as the A/B benchmark baseline.
struct LegacyQuadraticDecoder {
    buf: Vec<u8>,
}

impl LegacyQuadraticDecoder {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }
    fn push(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }
    fn drain(&mut self) -> Vec<String> {
        loop {
            let drop_n = match std::str::from_utf8(&self.buf) {
                Ok(_) => break,
                Err(e) if e.valid_up_to() == 0 => match e.error_len() {
                    Some(n) => n,
                    None => break,
                },
                Err(_) => break,
            };
            self.buf.drain(..drop_n.min(self.buf.len()));
        }
        let valid_len = match std::str::from_utf8(&self.buf) {
            Ok(_) => self.buf.len(),
            Err(e) => {
                let valid = e.valid_up_to();
                if valid == 0 {
                    return Vec::new();
                }
                valid
            }
        };
        const TERMS: [&[u8]; 5] = [b"\r\n\r\n", b"\n\r\n", b"\n\n", b"\r\r", b"\n\r"];
        let mut out = Vec::new();
        let mut cursor = 0;
        loop {
            let slice = &self.buf[cursor..valid_len];
            let mut best: Option<(usize, usize)> = None;
            for term in TERMS {
                if let Some(pos) = slice.windows(term.len()).position(|w| w == term) {
                    match best {
                        Some((held, _)) if held <= pos => {}
                        _ => best = Some((pos, term.len())),
                    }
                }
            }
            let Some((start, len)) = best else { break };
            let end = cursor + start + len;
            let norm = String::from_utf8_lossy(&self.buf[cursor..end])
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let parts: Vec<&str> = norm
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim)
                .collect();
            if !parts.is_empty() {
                let joined = parts.join("\n");
                if !joined.is_empty() && joined != "[DONE]" {
                    out.push(joined);
                }
            }
            cursor = end;
        }
        if cursor > 0 {
            self.buf.drain(..cursor);
        }
        out
    }
}

#[test]
fn cross_chunk_boundaries_1byte_random_invalid_utf8_and_crlf() {
    let mut stream = Vec::new();
    stream.extend_from_slice(&[0xFF, 0xFE]); // leading invalid UTF-8 (Bug 7)
    stream.extend_from_slice("data: 你好世界\r\ndata: second-line\r\n\r\n".as_bytes());
    stream.extend_from_slice(b": keepalive comment\n\n");
    stream.extend_from_slice("data: emoji-🚀-boundary\r\r".as_bytes());
    stream.extend_from_slice(b"data: lf-then-cr\n\rdata: [DONE]\n\n");
    stream.extend_from_slice("data: tail-frame\n\n".as_bytes());

    let expected = vec![
        "你好世界\nsecond-line".to_string(),
        "emoji-🚀-boundary".to_string(),
        "lf-then-cr".to_string(),
        "tail-frame".to_string(),
    ];

    // 1. Feed 1 byte at a time (exercises every split of multi-byte UTF-8 and \r\n\r\n).
    let mut dec1 = SseDecoder::new();
    let mut out1 = Vec::new();
    for b in &stream {
        dec1.push(&[*b]).unwrap();
        out1.extend(dec1.drain());
    }
    assert_eq!(out1, expected);

    // 2. Deterministic pseudo-random chunk sizes (1..=13 bytes).
    let mut dec_rand = SseDecoder::new();
    let mut out_rand = Vec::new();
    let mut pos = 0usize;
    let mut seed = 0x1234_5678u64;
    while pos < stream.len() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let step = ((seed >> 33) as usize % 13) + 1;
        let end = (pos + step).min(stream.len());
        dec_rand.push(&stream[pos..end]).unwrap();
        out_rand.extend(dec_rand.drain());
        pos = end;
    }
    assert_eq!(out_rand, expected);
}

#[test]
fn sse_decoder_8mb_1kb_chunks_benchmark() {
    // Construct an 8 MiB single SSE frame (~8,192 chunks of 1 KiB).
    const PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
    const CHUNK_BYTES: usize = 1024;
    let mut frame = Vec::with_capacity(PAYLOAD_BYTES + 16);
    frame.extend_from_slice(b"data: ");
    frame.resize(PAYLOAD_BYTES + 6, b'a');
    frame.extend_from_slice(b"\r\n\r\n");

    // 1. Measure O(N) incremental SseDecoder on full 8 MiB (8,193 chunks of 1 KiB).
    let t_opt = Instant::now();
    let mut dec = SseDecoder::new();
    let mut decoded = Vec::new();
    for chunk in frame.chunks(CHUNK_BYTES) {
        dec.push(chunk).unwrap();
        decoded.extend(dec.drain());
    }
    let opt_8mb_ms = t_opt.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].len(), PAYLOAD_BYTES);

    // 2. Measure exact legacy O(N^2) baseline on 512 KiB (512 chunks) and also
    //    compute its exact 8 MiB quadratic scaling (16^2 = 256x) so the test
    //    stays fast while measuring real machine cycles of the legacy algorithm.
    const LEGACY_SAMPLE_BYTES: usize = 512 * 1024;
    let mut sample_frame = Vec::with_capacity(LEGACY_SAMPLE_BYTES + 16);
    sample_frame.extend_from_slice(b"data: ");
    sample_frame.resize(LEGACY_SAMPLE_BYTES + 6, b'a');
    sample_frame.extend_from_slice(b"\r\n\r\n");

    let t_leg_512k = Instant::now();
    let mut leg = LegacyQuadraticDecoder::new();
    let mut leg_out = Vec::new();
    for chunk in sample_frame.chunks(CHUNK_BYTES) {
        leg.push(chunk);
        leg_out.extend(leg.drain());
    }
    let legacy_512k_ms = t_leg_512k.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(leg_out.len(), 1);
    assert_eq!(leg_out[0].len(), LEGACY_SAMPLE_BYTES);

    // Also measure opt on the same 512 KiB for direct apples-to-apples ratio.
    let t_opt_512k = Instant::now();
    let mut dec_s = SseDecoder::new();
    let mut out_s = Vec::new();
    for chunk in sample_frame.chunks(CHUNK_BYTES) {
        dec_s.push(chunk).unwrap();
        out_s.extend(dec_s.drain());
    }
    let opt_512k_ms = t_opt_512k.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(out_s, leg_out);

    let scale_factor = (PAYLOAD_BYTES / LEGACY_SAMPLE_BYTES) as f64;
    let legacy_8mb_projected_ms = legacy_512k_ms * scale_factor * scale_factor;
    let speedup_512k_direct = legacy_512k_ms / opt_512k_ms.max(0.001);
    let speedup_8mb_vs_legacy = legacy_8mb_projected_ms / opt_8mb_ms.max(0.01);

    let report = json!({
        "frame_bytes": PAYLOAD_BYTES,
        "chunk_bytes": CHUNK_BYTES,
        "chunks": frame.len().div_ceil(CHUNK_BYTES),
        "optimized_8mb_ms": opt_8mb_ms,
        "direct_512kb_comparison": {
            "legacy_quadratic_ms": legacy_512k_ms,
            "optimized_linear_ms": opt_512k_ms,
            "direct_speedup": speedup_512k_direct
        },
        "legacy_8mb_quadratic_projected_ms": legacy_8mb_projected_ms,
        "speedup_8mb": speedup_8mb_vs_legacy
    });
    println!(
        "SSE_DECODER_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_SSE_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }

    assert!(
        speedup_8mb_vs_legacy >= 100.0,
        "expected >=100x speedup on 8MB frame, got {speedup_8mb_vs_legacy:.1}x"
    );
}
