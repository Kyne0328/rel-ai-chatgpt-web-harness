//! Ordinary textual byte receipts. The descriptor entry accepts only an
//! existing read-only, regular-file descriptor. No path, authorization, file
//! discovery, process, mutation, connector or serialization transport here.
pub mod selection;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, time::Instant};

pub const MAX_FILE_BYTES: usize = 96 * 1024;
pub const MAX_INSTALLED_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const INSTALLED_STREAM_AT: usize = 512 * 1024;
const MAX_LINE: u64 = 10_000_000;

#[cfg(target_os = "linux")]
pub const MAX_WINDOW_LINES: u64 = 256;
#[cfg(target_os = "linux")]
pub const MIN_REPLY_BYTES: usize = 1_000;
#[cfg(target_os = "linux")]
pub const MAX_REPLY_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    InvalidWindow,
    NonText,
    Unavailable,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineRange {
    pub start_line: u64,
    pub end_line: u64,
    pub total_lines: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub sha256: String,
    pub bytes: usize,
    pub returned_bytes: usize,
    pub line_count: u64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_range: Option<LineRange>,
    pub content: String,
}

fn valid_range(start: Option<u64>, end: Option<u64>) -> bool {
    start
        .into_iter()
        .chain(end)
        .all(|line| (1..=MAX_LINE).contains(&line))
        && !matches!((start, end), (Some(a), Some(b)) if b < a)
}

/// Render the exact legacy ordinary text selection for bytes already read
/// under the caller's policy. The caller owns path labels and outer receipts.
/// An empty file has zero lines; a trailing newline starts the final empty
/// line; no normalization of CRLF, BOM, or valid replacement characters.
pub fn render_bytes(
    bytes: &[u8],
    start: Option<u64>,
    end: Option<u64>,
    max_bytes: usize,
) -> Result<Receipt, ReadError> {
    validate_shape(bytes, start, end, MAX_FILE_BYTES)?;
    let text = std::str::from_utf8(bytes).map_err(|_| ReadError::NonText)?;
    if text.contains('\0') {
        return Err(ReadError::NonText);
    }
    Ok(render_text(bytes, text, start, end, max_bytes))
}

/// Match the installed host's ordinary-file decoding policy for already
/// admitted bytes, without changing the strict explicit-grant reader.
/// Return the decoded text for guidance while retaining the raw byte digest.
pub fn render_installed_bytes(
    bytes: &[u8],
    start: Option<u64>,
    end: Option<u64>,
    max_bytes: usize,
) -> Result<(Receipt, Cow<'_, str>), ReadError> {
    validate_shape(bytes, start, end, MAX_INSTALLED_FILE_BYTES)?;
    if bytes.iter().take(8000).any(|&byte| byte == 0) {
        return Err(ReadError::NonText);
    }
    let text = String::from_utf8_lossy(bytes);
    Ok((render_text(bytes, &text, start, end, max_bytes), text))
}

/// Selection and encoding for bytes supplied by an already-authorized owner.
pub enum StreamText<'a> {
    /// Large ordinary compact/unguided files clip before lossy decoding.
    OrdinaryRaw,
    /// Full ordinary guidance observes decoded chunks before clipping.
    OrdinaryFull(&'a mut dyn FnMut(&str)),
    /// Retained process output is text even with NUL bytes. Its owner owns
    /// the size bound, while selection clips the decoded text as stock Read.
    Retained,
}

/// Produce exact receipts using one pass over an already-admitted stream.
/// Keep only bounded windows and, where needed, full-file observations.
/// Callers can only publish a complete receipt and its observed shape on success.
pub fn render_installed_stream(
    input: &mut impl std::io::Read,
    expected_bytes: usize,
    windows: &[(Option<u64>, Option<u64>)],
    max_each: usize,
    deadline: Instant,
    mut text: StreamText<'_>,
) -> Result<Vec<Receipt>, ReadError> {
    use ReadError::{InvalidWindow, NonText, TimedOut, Unavailable};

    let ordinary = !matches!(text, StreamText::Retained);
    let decoded_selection = !matches!(text, StreamText::OrdinaryRaw);
    if ordinary && expected_bytes < INSTALLED_STREAM_AT {
        return Err(Unavailable);
    }
    if !(1..=100).contains(&windows.len())
        || windows.iter().any(|&(start, end)| !valid_range(start, end))
        || max_each
            .checked_mul(windows.len())
            .is_none_or(|n| n > 16 * 1024 * 1024)
    {
        return Err(InvalidWindow);
    }

    let mut selected: Vec<(Vec<u8>, bool)> = windows.iter().map(|_| (Vec::new(), false)).collect();
    let mut lines = 0u64;
    let mut hash = Sha256::new();
    const CHUNK: usize = 64 * 1024;
    let mut scanned = 0;
    let mut buffer = [0u8; CHUNK + 3];
    let mut carry = 0;
    while scanned < expected_bytes {
        if Instant::now() >= deadline {
            return Err(TimedOut);
        }
        let size = (expected_bytes - scanned).min(CHUNK);
        let end = carry + size;
        let read = &mut buffer[carry..end];
        let read_result = input.read_exact(read);
        if Instant::now() >= deadline {
            return Err(TimedOut);
        }
        read_result.map_err(|_| Unavailable)?;
        if ordinary && scanned == 0 && read.iter().take(8000).any(|&byte| byte == 0) {
            return Err(NonText);
        }
        hash.update(read);
        scanned += size;

        let decoded;
        let kept = if decoded_selection && scanned < expected_bytes {
            incomplete_utf8_suffix(&buffer[..end])
        } else {
            0
        };
        let part = &buffer[..end - kept];
        let part = if decoded_selection {
            decoded = String::from_utf8_lossy(part);
            if let StreamText::OrdinaryFull(observe) = &mut text {
                observe(&decoded);
            }
            decoded.as_bytes()
        } else {
            part
        };
        let before = lines.max(1);
        let after = before + part.iter().filter(|&&byte| byte == b'\n').count() as u64;
        for (&(start, end), (bytes, clipped)) in windows.iter().zip(&mut selected) {
            let first = start.unwrap_or(1);
            if *clipped || first > after || end.is_some_and(|last| last < before) {
                continue;
            }
            let selection = selection::scan(part, lines, first, end, max_each - bytes.len());
            bytes.extend_from_slice(&part[selection.from..selection.from + selection.len]);
            *clipped |= selection.truncated;
        }
        lines = after;
        buffer.copy_within(end - kept..end, 0);
        carry = kept;
    }
    if Instant::now() >= deadline {
        return Err(TimedOut);
    }
    let eof = input.read(&mut buffer[..1]);
    if Instant::now() >= deadline {
        return Err(TimedOut);
    }
    if eof.map_err(|_| Unavailable)? != 0 {
        return Err(Unavailable);
    }
    let sha256 = format!("{:x}", hash.finalize());
    let receipts = windows
        .iter()
        .zip(selected)
        .map(|(&(start, end), (raw, truncated))| {
            // Stock raw streaming also trims complete selections; a
            // decoded mode trims U+FFFD only when its window was clipped.
            let text = String::from_utf8_lossy(&raw);
            let content = if truncated || !decoded_selection {
                selection::trim_utf8(&text).to_owned()
            } else {
                text.into_owned()
            };
            let line_range = (start.is_some() || end.is_some()).then(|| {
                let first = start.unwrap_or(1);
                LineRange {
                    start_line: first,
                    end_line: selection::displayed_end(first, end, lines),
                    total_lines: lines,
                }
            });
            Receipt {
                sha256: sha256.clone(),
                bytes: scanned,
                returned_bytes: content.len(),
                line_count: lines,
                truncated,
                line_range,
                content,
            }
        })
        .collect();
    if Instant::now() >= deadline {
        return Err(TimedOut);
    }
    Ok(receipts)
}

// A non-final chunk can end in a prefix of one UTF-8 code point. Use the
// standard decoder to distinguish a valid incomplete prefix from malformed
// bytes; carry at most three raw bytes and emit each replacement only once.
fn incomplete_utf8_suffix(bytes: &[u8]) -> usize {
    let tail = &bytes[bytes.len().saturating_sub(3)..];
    let Some(lead) = tail.iter().rposition(|byte| byte & 0xc0 != 0x80) else {
        return 0;
    };
    let suffix = &tail[lead..];
    match std::str::from_utf8(suffix) {
        Err(problem) if problem.error_len().is_none() => suffix.len(),
        _ => 0,
    }
}

fn validate_shape(
    bytes: &[u8],
    start: Option<u64>,
    end: Option<u64>,
    limit: usize,
) -> Result<(), ReadError> {
    if !valid_range(start, end) {
        return Err(ReadError::InvalidWindow);
    }
    if bytes.len() > limit {
        return Err(ReadError::Unavailable);
    }
    Ok(())
}

fn render_text(
    bytes: &[u8],
    text: &str,
    start: Option<u64>,
    end: Option<u64>,
    max_bytes: usize,
) -> Receipt {
    let (selected, line_range, line_count) = select_lines(text, start, end);
    let truncated = selected.len() > max_bytes;
    let selected = if truncated {
        // Same clipping as the released UTF-8 path: never synthesize a
        // replacement char from a partial code point; trim clipped suffixes.
        let mut cutoff = max_bytes;
        while !selected.is_char_boundary(cutoff) {
            cutoff -= 1;
        }
        selection::trim_utf8(&selected[..cutoff])
    } else {
        selected
    };
    Receipt {
        sha256: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len(),
        returned_bytes: selected.len(),
        line_count,
        truncated,
        line_range,
        content: selected.into(),
    }
}

fn select_lines(
    text: &str,
    start: Option<u64>,
    end: Option<u64>,
) -> (&str, Option<LineRange>, u64) {
    let requested = start.is_some() || end.is_some();
    let start_line = start.unwrap_or(1);
    let chunk = selection::scan(text.as_bytes(), 0, start_line, end, usize::MAX);
    let line_count = chunk.lines;
    let slice = &text[chunk.from..chunk.from + chunk.len];
    if !requested {
        return (slice, None, line_count);
    }
    let displayed_end = selection::displayed_end(start_line, end, line_count);
    (
        slice,
        Some(LineRange {
            start_line,
            end_line: displayed_end,
            total_lines: line_count,
        }),
        line_count,
    )
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::{read_complete, read_descriptor_bytes, read_window};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_full_decoding_matches_buffered_across_chunks_and_stops_at_deadline() {
        use std::time::Duration;

        let mut bytes = vec![b'a'; INSTALLED_STREAM_AT + 7];
        bytes[65_534..65_538].copy_from_slice("🐝".as_bytes());
        bytes[131_071..131_074].copy_from_slice(&[0xe2, 0x82, b'!']);
        bytes[196_607..196_609].copy_from_slice(b"\r\n");
        let end = bytes.len();
        bytes[end - 2..].copy_from_slice(&[0xf0, 0x9f]);
        let windows = [(None, None), (Some(2), Some(2)), (Some(3), None)];
        let max = 70 * 1024;
        let mut observed = String::new();
        let streamed = render_installed_stream(
            &mut bytes.as_slice(),
            bytes.len(),
            &windows,
            max,
            Instant::now() + Duration::from_secs(5),
            StreamText::OrdinaryFull(&mut |part| observed.push_str(part)),
        )
        .unwrap();
        assert_eq!(observed, String::from_utf8_lossy(&bytes));
        for ((first, last), streamed) in windows.into_iter().zip(streamed) {
            let (buffered, _) = render_installed_bytes(&bytes, first, last, max).unwrap();
            assert_eq!(streamed, buffered);
        }

        let mut untouched = bytes.as_slice();
        assert_eq!(
            render_installed_stream(
                &mut untouched,
                bytes.len(),
                &windows,
                max,
                Instant::now(),
                StreamText::OrdinaryFull(&mut |_| panic!("expired execution cannot observe content")),
            ),
            Err(ReadError::TimedOut),
        );
        assert_eq!(untouched.len(), bytes.len());
    }

    #[test]
    fn exact_windows_keep_crlf_bom_trailing_empty_line_and_full_hash() {
        let text = "\u{feff}first\r\nsecond 🐝\r\nthird\n";
        let first = render_bytes(text.as_bytes(), Some(1), Some(1), 200).unwrap();
        let rest = render_bytes(text.as_bytes(), Some(2), Some(8), 200).unwrap();
        assert_eq!(first.content, "\u{feff}first\r\n");
        assert_eq!(rest.content, "second 🐝\r\nthird\n");
        assert_eq!(rest.line_count, 4);
        assert_eq!(rest.line_range.unwrap().end_line, 4);
        assert_eq!(rest.returned_bytes, rest.content.len());
        assert_eq!(rest.sha256, first.sha256);
        assert_eq!(rest.bytes, text.len());
        let empty_window = render_bytes(text.as_bytes(), Some(7), Some(8), 200).unwrap();
        assert_eq!(empty_window.content, "");
        assert_eq!(empty_window.line_range.unwrap().end_line, 6);
    }

    #[test]
    fn truncation_retains_only_whole_code_points_and_matches_legacy_suffix_rule() {
        let text = "a\u{fffd}🐝z";
        let cut = render_bytes(text.as_bytes(), Some(1), Some(1), 6).unwrap();
        assert!(cut.truncated);
        assert_eq!(cut.content, "a");
        assert_eq!(cut.returned_bytes, 1);
        assert_eq!(
            render_bytes("a\u{fffd}".as_bytes(), None, None, 10)
                .unwrap()
                .content,
            "a\u{fffd}"
        );
        let blank = render_bytes(b"", Some(1), Some(1), 0).unwrap();
        assert_eq!(blank.line_range.unwrap().end_line, 0);
        assert_eq!(blank.line_count, 0);
    }

    #[test]
    fn installed_text_decodes_lossily_but_hashes_original_bytes() {
        let data = b"x\xff\r\n\xf0\x9f";
        let (window, decoded) = render_installed_bytes(data, Some(1), Some(1), 1000).unwrap();
        assert_eq!(decoded, "x\u{fffd}\r\n\u{fffd}");
        assert_eq!(window.content, "x\u{fffd}\r\n");
        assert_eq!(window.returned_bytes, 6);
        assert_eq!(window.bytes, data.len());
        assert_eq!(window.sha256, format!("{:x}", Sha256::digest(data)));
        assert_eq!(window.line_count, 2);
        let (clipped, _) = render_installed_bytes(data, None, None, 4).unwrap();
        assert!(clipped.truncated);
        assert_eq!(clipped.content, "x");
    }

    #[test]
    fn installed_binary_cutoff_is_exact_and_strict_mode_is_unchanged() {
        let mut data = vec![b'x'; 8002];
        data[7999] = 0;
        assert_eq!(
            render_installed_bytes(&data, None, None, data.len()),
            Err(ReadError::NonText)
        );
        data[7999] = b'x';
        data[8000] = 0;
        let (receipt, _) = render_installed_bytes(&data, None, None, data.len()).unwrap();
        assert_eq!(receipt.content.as_bytes(), data);
        assert_eq!(
            render_bytes(&data, None, None, data.len()),
            Err(ReadError::NonText)
        );
    }

    #[test]
    fn rejects_invalid_utf8_nul_overlarge_and_malformed_ranges() {
        for bytes in [&[255_u8][..], b"a\0z"] {
            assert_eq!(
                render_bytes(bytes, Some(1), Some(1), 1000),
                Err(ReadError::NonText)
            );
        }
        assert_eq!(
            render_bytes(b"x", Some(2), Some(1), 1000),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            render_bytes(b"x", Some(0), None, 1000),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            render_bytes(b"x", None, Some(u64::MAX), 1000),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            render_bytes(&vec![b'x'; MAX_FILE_BYTES + 1], None, None, 1000),
            Err(ReadError::Unavailable)
        );
    }
}
