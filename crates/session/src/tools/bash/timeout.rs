//! Pure command-text timeout resolution for the bash tool.

pub(super) const MIN_TIMEOUT_SECS: u64 = 30;
pub(super) const MAX_TIMEOUT_SECS: u64 = 600;
const SLEEP_PADDING_SECS: u64 = 120;
/// Headroom added on top of explicit GNU `timeout N` commands so the inner
/// `timeout` finishes cleanly (SIGTERM + exit 124) instead of racing OpenCoder's
/// foreground deadline. Matches the default 120 s display / 130 s real buffer.
const TIMEOUT_MARGIN_SECS: u64 = 10;
const MAX_KILL_AFTER_SECS: u64 = 60;
const LEGACY_PROD_MIN_TIMEOUT_SECS: u64 = 120;

#[cfg(not(test))]
const LEGACY_MIN_TIMEOUT_SECS: u64 = LEGACY_PROD_MIN_TIMEOUT_SECS;
#[cfg(test)]
const LEGACY_MIN_TIMEOUT_SECS: u64 = 1;

#[derive(Debug, Eq, PartialEq)]
pub(super) struct ResolvedTimeout<'a> {
    pub command: &'a str,
    pub timeout_secs: u64,
    pub display_secs: u64,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct ParsedDuration {
    secs: u64,
    sub_second: bool,
}

#[derive(Debug, Default)]
struct CommandHints {
    timeout: Option<(u64, u64)>,
    sleep: Option<(u64, u64)>,
    has_other_command: bool,
}

/// Resolve the foreground deadline while preserving the established silent
/// `timeout N; command` prefix contract. The prefix is stripped before
/// execution; otherwise only unquoted command-position `timeout`/`sleep`
/// invocations (including env assignments, common wrappers, and shell control
/// keywords) influence the deadline and the original command is retained.
pub(super) fn resolve(
    command: &str,
    default_timeout_secs: u64,
    default_display_secs: u64,
) -> ResolvedTimeout<'_> {
    if let Some((raw, rest)) = parse_legacy_prefix(command) {
        let secs = raw.clamp(LEGACY_MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
        return ResolvedTimeout {
            command: rest,
            timeout_secs: secs,
            display_secs: secs,
        };
    }

    let hints = command_hints(command);
    let mut best: Option<(u64, u64)> = None;
    if hints.has_other_command || (hints.timeout.is_none() && hints.sleep.is_none()) {
        best = Some((default_timeout_secs, default_display_secs));
    }
    if let Some(candidate) = hints.timeout {
        best = pick_longer(best, candidate);
    }
    if let Some(candidate) = hints.sleep {
        best = pick_longer(best, candidate);
    }

    let (timeout_secs, display_secs) = best.unwrap_or((default_timeout_secs, default_display_secs));
    ResolvedTimeout {
        command,
        timeout_secs,
        display_secs,
    }
}

fn pick_longer(current: Option<(u64, u64)>, candidate: (u64, u64)) -> Option<(u64, u64)> {
    match current {
        Some(prev) if prev.0 >= candidate.0 => Some(prev),
        _ => Some(candidate),
    }
}

/// Parse the historical silent override prefix: `timeout <dur>; command`.
fn parse_legacy_prefix(command: &str) -> Option<(u64, &str)> {
    let rest = command.strip_prefix("timeout")?;
    let bytes = rest.as_bytes();
    let mut cursor = skip_hspace(bytes, 0);
    if cursor == 0 {
        return None;
    }
    let token_start = cursor;
    while bytes
        .get(cursor)
        .is_some_and(|b| !b.is_ascii_whitespace() && *b != b';')
    {
        cursor += 1;
    }
    let dur = parse_duration_token(&bytes[token_start..cursor])?;
    if dur.secs == 0 || dur.sub_second {
        return None;
    }
    cursor = skip_hspace(bytes, cursor);
    if bytes.get(cursor) != Some(&b';') {
        return None;
    }
    Some((dur.secs, &rest[cursor + 1..]))
}

/// Scan shell statements for unquoted command-position `timeout`/`sleep`
/// invocations. Quoted strings, comments, and ordinary arguments are ignored so
/// log text such as `echo 'sleep 600'` cannot extend foreground occupancy.
fn command_hints(command: &str) -> CommandHints {
    let bytes = command.as_bytes();
    let mut hints = CommandHints::default();
    let mut cursor = 0;
    let mut command_position = true;

    while cursor < bytes.len() {
        match bytes[cursor] {
            b' ' | b'\t' | b'\r' => cursor += 1,
            b'\n' | b';' | b'|' | b'&' | b'(' | b'{' => {
                command_position = true;
                cursor += 1;
            }
            b')' | b'}' => {
                command_position = false;
                cursor += 1;
            }
            b'#' if command_position => {
                cursor = bytes[cursor..]
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .map_or(bytes.len(), |offset| cursor + offset);
            }
            b'\'' | b'"' => {
                cursor = skip_quoted(bytes, cursor, bytes[cursor]);
                command_position = false;
            }
            _ => {
                let start = cursor;
                cursor = skip_word(bytes, cursor);
                if !command_position {
                    continue;
                }
                let word = &bytes[start..cursor];
                if is_env_assignment(word) || is_command_prefix_keyword(word) {
                    continue;
                }
                if is_structural_end_keyword(word) {
                    command_position = false;
                    continue;
                }
                let base = command_basename(word);
                if is_command_wrapper(base) {
                    cursor = skip_wrapper_options(base, bytes, cursor);
                    continue;
                }
                if base == b"timeout" {
                    if let Some(candidate) = parse_timeout_invocation(bytes, cursor) {
                        hints.timeout = pick_longer(hints.timeout, candidate);
                    } else {
                        hints.has_other_command = true;
                    }
                } else if base == b"sleep" {
                    if let Some(candidate) = parse_sleep_invocation(bytes, cursor) {
                        hints.sleep = pick_longer(hints.sleep, candidate);
                    } else {
                        hints.has_other_command = true;
                    }
                } else if base.eq_ignore_ascii_case(b"start-sleep") {
                    if let Some(candidate) = parse_start_sleep_invocation(bytes, cursor) {
                        hints.sleep = pick_longer(hints.sleep, candidate);
                    } else {
                        hints.has_other_command = true;
                    }
                } else {
                    hints.has_other_command = true;
                }
                command_position = false;
            }
        }
    }

    hints
}

fn command_basename(word: &[u8]) -> &[u8] {
    word.rsplit(|&b| b == b'/' || b == b'\\')
        .next()
        .unwrap_or(word)
}

fn is_env_assignment(word: &[u8]) -> bool {
    let Some(eq) = word.iter().position(|&b| b == b'=') else {
        return false;
    };
    if eq == 0 {
        return false;
    }
    let name = &word[..eq];
    (name[0].is_ascii_alphabetic() || name[0] == b'_')
        && name[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_command_prefix_keyword(word: &[u8]) -> bool {
    matches!(
        word,
        b"if" | b"then" | b"elif" | b"else" | b"do" | b"while" | b"until" | b"!" | b"coproc"
    )
}

fn is_structural_end_keyword(word: &[u8]) -> bool {
    matches!(word, b"fi" | b"done" | b"esac")
}

fn is_command_wrapper(base: &[u8]) -> bool {
    matches!(
        base,
        b"env"
            | b"sudo"
            | b"time"
            | b"exec"
            | b"command"
            | b"builtin"
            | b"nohup"
            | b"nice"
            | b"ionice"
            | b"stdbuf"
            | b"setsid"
    )
}

fn skip_wrapper_options(wrapper: &[u8], bytes: &[u8], mut cursor: usize) -> usize {
    loop {
        let next = skip_hspace(bytes, cursor);
        let Some((token, after)) = peek_plain_word(bytes, next) else {
            return cursor;
        };
        if token == b"--" {
            return after;
        }
        if matches!(wrapper, b"env" | b"sudo") && is_env_assignment(token) {
            cursor = after;
            continue;
        }
        if !token.starts_with(b"-") || token == b"-" {
            return cursor;
        }
        cursor = after;
        if wrapper_option_takes_arg(wrapper, token) {
            let arg_pos = skip_hspace(bytes, cursor);
            if let Some((_, after_arg)) = peek_plain_word(bytes, arg_pos) {
                cursor = after_arg;
            }
        }
    }
}

fn wrapper_option_takes_arg(wrapper: &[u8], opt: &[u8]) -> bool {
    match wrapper {
        b"env" => matches!(
            opt,
            b"-u" | b"--unset" | b"-C" | b"--chdir" | b"-S" | b"--split-string"
        ),
        b"sudo" => matches!(
            opt,
            b"-u" | b"-g" | b"-C" | b"-D" | b"-h" | b"-p" | b"-r" | b"-t" | b"-T" | b"-U"
        ),
        b"nice" => matches!(opt, b"-n" | b"--adjustment"),
        b"ionice" => matches!(opt, b"-c" | b"-n" | b"--class" | b"--classdata"),
        b"stdbuf" => matches!(
            opt,
            b"-i" | b"-o" | b"-e" | b"--input" | b"--output" | b"--error"
        ),
        b"time" => matches!(opt, b"-o" | b"-f"),
        b"exec" => opt == b"-a",
        _ => false,
    }
}

/// Parse GNU `timeout [OPTION]... DURATION COMMAND...`, extracting both the
/// primary duration and any `-k`/`--kill-after` grace period.
fn parse_timeout_invocation(bytes: &[u8], mut cursor: usize) -> Option<(u64, u64)> {
    let mut kill_after_secs = 0u64;
    let mut after_double_dash = false;

    loop {
        let next = skip_hspace(bytes, cursor);
        if next == cursor {
            return None;
        }
        let (token, after) = peek_plain_word(bytes, next)?;
        if !after_double_dash && token == b"--" {
            after_double_dash = true;
            cursor = after;
            continue;
        }
        if !after_double_dash && token.starts_with(b"-") && token.len() > 1 {
            if let Some(val) = token
                .strip_prefix(b"--kill-after=")
                .or_else(|| token.strip_prefix(b"-k").filter(|s| !s.is_empty()))
            {
                if let Some(d) = parse_duration_token(val) {
                    kill_after_secs = kill_after_secs.max(d.secs);
                }
                cursor = after;
                continue;
            }
            if matches!(token, b"-k" | b"--kill-after") {
                let arg_pos = skip_hspace(bytes, after);
                let (val, after_val) = peek_plain_word(bytes, arg_pos)?;
                if let Some(d) = parse_duration_token(val) {
                    kill_after_secs = kill_after_secs.max(d.secs);
                }
                cursor = after_val;
                continue;
            }
            if matches!(token, b"-s" | b"--signal") {
                let arg_pos = skip_hspace(bytes, after);
                let (_, after_val) = peek_plain_word(bytes, arg_pos)?;
                cursor = after_val;
                continue;
            }
            if token.starts_with(b"--signal=")
                || token.starts_with(b"-s")
                || matches!(
                    token,
                    b"--preserve-status" | b"--foreground" | b"-v" | b"--verbose"
                )
            {
                cursor = after;
                continue;
            }
            return None;
        }

        let dur = parse_duration_token(token)?;
        // GNU `timeout 0 cmd` disables timeout altogether; do not shrink to 30s.
        if dur.secs == 0 {
            return None;
        }
        let display = dur.secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
        let kill_grace = kill_after_secs.min(MAX_KILL_AFTER_SECS);
        let real = display
            .saturating_add(TIMEOUT_MARGIN_SECS)
            .saturating_add(kill_grace);
        return Some((real, display));
    }
}

/// Parse GNU `sleep DURATION...` (supports `s`/`m`/`h`/`d` suffixes and sums
/// multiple duration arguments). Sub-second polling sleeps (e.g. `sleep 0.01`)
/// are intentionally ignored so polling loops keep the default deadline.
fn parse_sleep_invocation(bytes: &[u8], mut cursor: usize) -> Option<(u64, u64)> {
    let mut total_secs = 0u64;
    let mut parsed_any = false;
    let mut all_sub_second = true;

    loop {
        let next = skip_hspace(bytes, cursor);
        if next == cursor {
            break;
        }
        let Some((token, after)) = peek_plain_word(bytes, next) else {
            break;
        };
        let Some(dur) = parse_duration_token(token) else {
            break;
        };
        parsed_any = true;
        if !dur.sub_second {
            all_sub_second = false;
        }
        total_secs = total_secs.saturating_add(dur.secs);
        cursor = after;
    }

    if !parsed_any || all_sub_second {
        return None;
    }
    let secs =
        SLEEP_PADDING_SECS.saturating_add(total_secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS));
    Some((secs, secs))
}

/// Parse PowerShell `Start-Sleep [-Seconds|-s] N` or `Start-Sleep -Milliseconds|-m N`.
/// Sub-second sleeps (`< 1s`) are ignored so polling loops keep the default deadline.
fn parse_start_sleep_invocation(bytes: &[u8], cursor: usize) -> Option<(u64, u64)> {
    let first_pos = skip_hspace(bytes, cursor);
    if first_pos == cursor {
        return None;
    }
    let (first, after_first) = peek_plain_word(bytes, first_pos)?;
    let (dur, is_millis) = if first.eq_ignore_ascii_case(b"-seconds")
        || first.eq_ignore_ascii_case(b"-s")
    {
        let val_pos = skip_hspace(bytes, after_first);
        let (val, _) = peek_plain_word(bytes, val_pos)?;
        (parse_duration_token(val)?, false)
    } else if first.eq_ignore_ascii_case(b"-milliseconds") || first.eq_ignore_ascii_case(b"-m") {
        let val_pos = skip_hspace(bytes, after_first);
        let (val, _) = peek_plain_word(bytes, val_pos)?;
        (parse_duration_token(val)?, true)
    } else if first.starts_with(b"-") {
        return None;
    } else {
        (parse_duration_token(first)?, false)
    };

    let secs = if is_millis {
        if dur.sub_second || dur.secs < 1000 {
            return None;
        }
        dur.secs.div_ceil(1000)
    } else {
        if dur.sub_second {
            return None;
        }
        dur.secs
    };
    let padded = SLEEP_PADDING_SECS.saturating_add(secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS));
    Some((padded, padded))
}

fn parse_duration_token(token: &[u8]) -> Option<ParsedDuration> {
    if token.is_empty() {
        return None;
    }
    let (num_part, mult): (&[u8], u128) = match token.last()? {
        b's' => (&token[..token.len() - 1], 1),
        b'm' => (&token[..token.len() - 1], 60),
        b'h' => (&token[..token.len() - 1], 3600),
        b'd' => (&token[..token.len() - 1], 86_400),
        b if b.is_ascii_digit() || *b == b'.' => (token, 1),
        _ => return None,
    };
    if num_part.is_empty() {
        return None;
    }

    let (int_bytes, frac_bytes) = match num_part.iter().position(|&b| b == b'.') {
        Some(dot) => (&num_part[..dot], &num_part[dot + 1..]),
        None => (num_part, &[][..]),
    };
    if int_bytes.is_empty() && frac_bytes.is_empty() {
        return None;
    }
    if !int_bytes.iter().all(u8::is_ascii_digit) || !frac_bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }

    let int_val = parse_u128_saturating(int_bytes);
    let whole = int_val.saturating_mul(mult);

    let k = frac_bytes.len().min(9);
    let scale = 10u128.pow(k as u32);
    let frac_prefix = parse_u128_saturating(&frac_bytes[..k]);
    let has_tail_nonzero = frac_bytes[k..].iter().any(|&b| b != b'0');
    let frac_num = frac_prefix.saturating_mul(mult);
    let frac_secs =
        (frac_num / scale).saturating_add(u128::from((frac_num % scale != 0) || has_tail_nonzero));

    let sub_second = whole == 0 && frac_num < scale && (frac_num > 0 || has_tail_nonzero);
    let total = whole.saturating_add(frac_secs).min(u128::from(u64::MAX)) as u64;
    Some(ParsedDuration {
        secs: total,
        sub_second,
    })
}

fn parse_u128_saturating(digits: &[u8]) -> u128 {
    digits.iter().fold(0u128, |value, digit| {
        value
            .saturating_mul(10)
            .saturating_add(u128::from(digit - b'0'))
    })
}

fn skip_hspace(bytes: &[u8], mut cursor: usize) -> usize {
    while bytes
        .get(cursor)
        .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r'))
    {
        cursor += 1;
    }
    cursor
}

fn peek_plain_word(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let first = *bytes.get(start)?;
    if first.is_ascii_whitespace() || b";|&(){}#\'\"`".contains(&first) {
        return None;
    }
    let end = skip_word(bytes, start);
    (end > start).then_some((&bytes[start..end], end))
}

fn skip_word(bytes: &[u8], mut cursor: usize) -> usize {
    while let Some(byte) = bytes.get(cursor) {
        if byte.is_ascii_whitespace() || b";|&(){}".contains(byte) {
            break;
        }
        if *byte == b'\\' && cursor + 1 < bytes.len() {
            cursor += 2;
        } else if matches!(*byte, b'\'' | b'"') {
            cursor = skip_quoted(bytes, cursor, *byte);
        } else {
            cursor += 1;
        }
    }
    cursor
}

fn skip_quoted(bytes: &[u8], mut cursor: usize, quote: u8) -> usize {
    cursor += 1;
    while cursor < bytes.len() {
        if bytes[cursor] == quote {
            return cursor + 1;
        }
        if quote == b'"' && bytes[cursor] == b'\\' && cursor + 1 < bytes.len() {
            cursor += 2;
        } else {
            cursor += 1;
        }
    }
    cursor
}

#[cfg(test)]
#[path = "timeout_tests.rs"]
mod tests;
