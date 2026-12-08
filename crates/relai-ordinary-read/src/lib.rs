//! Ordinary textual byte receipts. The descriptor entry accepts only an
//! existing read-only, regular-file descriptor. No path, authorization, file
//! discovery, process, mutation, connector or serialization transport here.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::borrow::Cow;

pub const MAX_FILE_BYTES: usize = 96 * 1024;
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
    validate_shape(bytes, start, end)?;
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
    validate_shape(bytes, start, end)?;
    if bytes.iter().take(8000).any(|&byte| byte == 0) {
        return Err(ReadError::NonText);
    }
    let text = String::from_utf8_lossy(bytes);
    Ok((render_text(bytes, &text, start, end, max_bytes), text))
}

fn validate_shape(bytes: &[u8], start: Option<u64>, end: Option<u64>) -> Result<(), ReadError> {
    if !valid_range(start, end) {
        return Err(ReadError::InvalidWindow);
    }
    if bytes.len() > MAX_FILE_BYTES {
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
        selected[..cutoff].trim_end_matches('\u{fffd}')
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
    let mut line_count = u64::from(!text.is_empty());
    let mut start_offset = 0;
    let mut end_offset = text.len();
    for (offset, byte) in text.bytes().enumerate() {
        if byte != b'\n' {
            continue;
        }
        line_count += 1;
        if start_line == line_count {
            start_offset = offset + 1;
        }
        if end.is_some_and(|end_line| end_line + 1 == line_count) {
            end_offset = offset + 1;
        }
    }
    if !requested {
        return (text, None, line_count);
    }
    let actual_end = end.unwrap_or(line_count).min(line_count);
    let (slice, displayed_end) = if start_line <= actual_end {
        (&text[start_offset..end_offset], actual_end)
    } else {
        ("", start_line - 1)
    };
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
