//! Zero-allocation character-count estimator for [`crate::Message`] and
//! [`serde_json::Value`], matching `Message::estimate_chars().chars().count()`
//! and `serde_json::to_string(v).chars().count()` char-for-char without
//! constructing intermediate `String` buffers.

use std::fmt::Write as _;

use crate::message::{ContentBlock, Message};

const IMAGE_PLACEHOLDER_CHARS: usize = 1024;

/// Per-byte contribution to the Unicode scalar (`char`) count of a JSON-escaped
/// string literal (excluding the outer `"` quotes):
/// - `0x00..=0x1F`: `6` (`\u00XX`), except `\b \t \n \f \r` which are `2`
/// - `"` and `\`: `2`
/// - other ASCII `0x20..=0x7F`: `1`
/// - UTF-8 continuation bytes `0x80..=0xBF`: `0`
/// - UTF-8 leading bytes `0xC0..=0xFF`: `1` (serde_json emits non-ASCII verbatim)
const JSON_CHAR_LEN: [u8; 256] = build_json_char_len();

const fn build_json_char_len() -> [u8; 256] {
    let mut table = [1u8; 256];
    let mut i = 0usize;
    while i < 0x20 {
        table[i] = 6;
        i += 1;
    }
    table[0x08] = 2; // \b
    table[0x09] = 2; // \t
    table[0x0A] = 2; // \n
    table[0x0C] = 2; // \f
    table[0x0D] = 2; // \r
    table[b'"' as usize] = 2;
    table[b'\\' as usize] = 2;
    let mut c = 0x80usize;
    while c < 0xC0 {
        table[c] = 0;
        c += 1;
    }
    table
}

/// Fast UTF-8 Unicode scalar (`char`) count: SIMD `is_ascii()` fast path for
/// pure-ASCII text, auto-vectorized 8-byte chunk non-continuation scan otherwise.
#[inline]
pub fn str_char_count(s: &str) -> usize {
    if s.is_ascii() {
        return s.len();
    }
    let (chunks, rem) = s.as_bytes().as_chunks::<8>();
    let mut count = 0usize;
    for chunk in chunks {
        let mut c = 0usize;
        for &b in chunk {
            c += usize::from((b & 0xC0) != 0x80);
        }
        count += c;
    }
    for &b in rem {
        count += usize::from((b & 0xC0) != 0x80);
    }
    count
}

/// Exact `serde_json::to_string(s).chars().count()` with zero heap allocations.
/// Single-pass 8-byte unrolled table lookup (zero branches, zero double-scans).
#[inline]
pub fn json_escaped_str_char_len(s: &str) -> usize {
    let (chunks, rem) = s.as_bytes().as_chunks::<8>();
    let mut len = 2usize; // opening & closing quotes
    for chunk in chunks {
        len += JSON_CHAR_LEN[chunk[0] as usize] as usize
            + JSON_CHAR_LEN[chunk[1] as usize] as usize
            + JSON_CHAR_LEN[chunk[2] as usize] as usize
            + JSON_CHAR_LEN[chunk[3] as usize] as usize
            + JSON_CHAR_LEN[chunk[4] as usize] as usize
            + JSON_CHAR_LEN[chunk[5] as usize] as usize
            + JSON_CHAR_LEN[chunk[6] as usize] as usize
            + JSON_CHAR_LEN[chunk[7] as usize] as usize;
    }
    for &b in rem {
        len += JSON_CHAR_LEN[b as usize] as usize;
    }
    len
}

struct CharCountWriter(usize);

impl std::fmt::Write for CharCountWriter {
    #[inline]
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0 += str_char_count(s);
        Ok(())
    }
}

#[inline]
fn number_char_len(n: &serde_json::Number) -> usize {
    if let Some(u) = n.as_u64() {
        return if u == 0 { 1 } else { u.ilog10() as usize + 1 };
    }
    if let Some(i) = n.as_i64() {
        // Negative integer (`u64` branch already handled >= 0)
        return 1 + (i.unsigned_abs().ilog10() as usize + 1);
    }
    let mut w = CharCountWriter(0);
    let _ = write!(&mut w, "{n}");
    w.0
}

/// Exact `serde_json::to_string(value).unwrap_or_default().chars().count()`
/// with zero heap allocations.
pub fn json_serialized_char_len(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Null => 4,
        serde_json::Value::Bool(true) => 4,
        serde_json::Value::Bool(false) => 5,
        serde_json::Value::Number(n) => number_char_len(n),
        serde_json::Value::String(s) => json_escaped_str_char_len(s),
        serde_json::Value::Array(items) => {
            let mut len = 2 + items.len().saturating_sub(1);
            for item in items {
                len += json_serialized_char_len(item);
            }
            len
        }
        serde_json::Value::Object(map) => {
            let mut len = 2 + map.len().saturating_sub(1);
            for (k, v) in map {
                len += json_escaped_str_char_len(k) + 1 + json_serialized_char_len(v);
            }
            len
        }
    }
}

/// Exact `Message::estimate_chars().chars().count()` with zero heap allocations.
pub fn message_estimated_char_count(msg: &Message) -> usize {
    let mut total = 0usize;
    for block in &msg.blocks {
        match block {
            ContentBlock::Text { text } | ContentBlock::Reasoning { text } => {
                total += str_char_count(text);
            }
            ContentBlock::ToolUse { name, input, .. } => {
                total += str_char_count(name);
                total += json_serialized_char_len(input);
            }
            ContentBlock::ToolResult {
                content, images, ..
            } => {
                total += str_char_count(content);
                total += images.len() * IMAGE_PLACEHOLDER_CHARS;
            }
            ContentBlock::Image { .. } => {
                total += IMAGE_PLACEHOLDER_CHARS;
            }
        }
        total += 1; // trailing '\n'
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_len_matches_serde_to_string_for_escapes_unicode_and_numbers() {
        let mut all_ctrl = String::new();
        for c in 0u8..=0x7F {
            all_ctrl.push(c as char);
        }
        let samples = vec![
            json!(null),
            json!(true),
            json!(false),
            json!(0),
            json!(1),
            json!(-1),
            json!(u64::MAX),
            json!(i64::MIN),
            json!(0.0),
            json!(-0.0),
            json!(1.5),
            json!(1e-30),
            json!(1e30),
            json!(all_ctrl),
            json!("你好世界 🚀 \u{2028}\u{2029} \"quoted\" \\path\\to\\file\t\n\r\x08\x0c\x00\x1f"),
            json!([]),
            json!({}),
            json!({"a": [1, "x\ny", {"嵌套": true, "z": -42.125}], "empty": ""}),
        ];
        for sample in samples {
            let expected = serde_json::to_string(&sample).unwrap().chars().count();
            assert_eq!(
                json_serialized_char_len(&sample),
                expected,
                "mismatch for {sample}"
            );
        }
    }

    #[test]
    fn message_estimated_char_count_matches_estimate_chars_exactly() {
        let mut msg = Message::assistant("m1");
        msg.blocks.push(ContentBlock::Text {
            text: "Hello 世界 🌍\nline2".into(),
        });
        msg.blocks.push(ContentBlock::Reasoning {
            text: "thinking about \"quotes\" & \\slashes\\".into(),
        });
        msg.blocks.push(ContentBlock::ToolUse {
            id: "c1".into(),
            name: "read_file".into(),
            input: json!({"path": "/tmp/测试\t文件.rs", "offset": 1, "limit": 200, "flags": [true, null, -3.5]}),
        });
        msg.blocks.push(ContentBlock::ToolResult {
            tool_use_id: "c1".into(),
            content: "ok\x00\x1b[31mred".into(),
            is_error: false,
            images: vec!["data:image/png;base64,AAA".into(), "https://img".into()],
        });
        msg.blocks.push(ContentBlock::Image {
            url: "data:image/png;base64,BBB".into(),
            detail: Some("high".into()),
        });
        assert_eq!(
            msg.estimated_char_count(),
            msg.estimate_chars().chars().count()
        );
    }
}
