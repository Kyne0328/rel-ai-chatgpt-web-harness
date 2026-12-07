//! Bounded line-window collection, validation and whole-file digest from one pre-admitted stable descriptor.
//! No file selection, path access, filesystem discovery, or MCP transport belongs here.
use sha2::{Digest, Sha256};
use std::io::Read;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_WINDOWS: usize = 8;
pub(crate) const MAX_WINDOW_BATCH_BYTES: usize = 16 * 1024;
const LEGACY_MAX_BYTES: u64 = 96 * 1024;
const RELEASE_STREAM_THRESHOLD: u64 = 512 * 1024;
const CHUNK_BYTES: usize = 16 * 1024;
const REFUSED: &str = "Large range denied or stable granted text unavailable.";
#[derive(Clone, Copy)]
pub struct Window {
    pub start: u64,
    pub end: u64,
    pub bytes: usize,
}

#[cfg(feature = "single-window-scan")]
pub struct Observation {
    pub bytes: u64,
    pub sha: String,
    pub lines: u64,
    pub selected: String,
    pub truncated: bool,
}

pub(crate) struct WindowObservation {
    pub selected: String,
    pub truncated: bool,
}

pub(crate) struct BatchObservation {
    pub bytes: u64,
    pub sha: String,
    pub lines: u64,
    pub(crate) windows: Vec<WindowObservation>,
}

impl Window {
    fn include(self, line: u64, raw: &[u8], selected: &mut Vec<u8>, truncated: &mut bool) {
        if line < self.start || line > self.end || raw.is_empty() {
            return;
        }
        let allowed = raw.len().min(self.bytes - selected.len());
        selected.extend_from_slice(&raw[..allowed]);
        *truncated |= allowed != raw.len();
    }
}

/// Consume one stream of exactly its pre-checked descriptor length, carry at
/// most three bytes across UTF-8 chunk boundaries, and never keep the full file.
#[cfg(feature = "single-window-scan")]
pub fn scan(
    input: &mut dyn Read,
    expected_bytes: u64,
    window: Window,
) -> Result<Observation, &'static str> {
    let mut batch = scan_many(input, expected_bytes, &[window])?;
    let WindowObservation {
        selected,
        truncated,
    } = batch.windows.pop().ok_or(REFUSED)?;
    Ok(Observation {
        bytes: batch.bytes,
        sha: batch.sha,
        lines: batch.lines,
        selected,
        truncated,
    })
}

/// One pass and digest for all already-validated windows. Keep request order
/// without read-ahead storage, reopening, or another file selection.
pub(crate) fn scan_many(
    input: &mut dyn Read,
    expected_bytes: u64,
    windows: &[Window],
) -> Result<BatchObservation, &'static str> {
    if !(LEGACY_MAX_BYTES + 1..=MAX_FILE_BYTES).contains(&expected_bytes)
        || !(1..=MAX_WINDOWS).contains(&windows.len())
        || windows
            .iter()
            .any(|w| w.start == 0 || w.end < w.start || w.bytes > MAX_WINDOW_BATCH_BYTES)
        || (windows.len() > 1
            && windows
                .iter()
                .try_fold(0usize, |sum, w| sum.checked_add(w.bytes))
                .is_none_or(|sum| sum > MAX_WINDOW_BATCH_BYTES))
    {
        return Err(REFUSED);
    }
    let mut buf = [0u8; CHUNK_BYTES + 3];
    let mut carry = 0;
    let mut scanned = 0;
    let mut line = 1;
    let mut digest = Sha256::new();
    let mut selections = windows
        .iter()
        .map(|w| (Vec::with_capacity(w.bytes), false))
        .collect::<Vec<_>>();
    while scanned < expected_bytes {
        let width = ((expected_bytes - scanned) as usize).min(CHUNK_BYTES);
        let pulled = input
            .read(&mut buf[carry..carry + width])
            .map_err(|_| REFUSED)?;
        if pulled == 0 || pulled > width {
            return Err(REFUSED);
        }
        let used = carry + pulled;
        let chunk = &buf[carry..used];
        if chunk
            .iter()
            .any(|&byte| byte < 0x20 && !matches!(byte, b'\r' | b'\n' | b'\t'))
        {
            return Err(REFUSED);
        }
        digest.update(chunk);
        let mut start = 0;
        for (offset, byte) in chunk.iter().copied().enumerate() {
            if byte == b'\n' {
                for (window, (selected, truncated)) in windows.iter().zip(&mut selections) {
                    window.include(line, &chunk[start..=offset], selected, truncated);
                }
                line += 1;
                start = offset + 1;
            }
        }
        for (window, (selected, truncated)) in windows.iter().zip(&mut selections) {
            window.include(line, &chunk[start..], selected, truncated);
        }
        scanned += pulled as u64;
        carry = match std::str::from_utf8(&buf[..used]) {
            Ok(_) => 0,
            Err(error) if error.error_len().is_none() => {
                let tail = used - error.valid_up_to();
                if tail > 3 {
                    return Err(REFUSED);
                }
                buf.copy_within(error.valid_up_to()..used, 0);
                tail
            }
            Err(_) => return Err(REFUSED),
        };
    }
    if carry != 0 || input.read(&mut buf[..1]).map_err(|_| REFUSED)? != 0 {
        return Err(REFUSED);
    }
    let windows = selections
        .into_iter()
        .map(|(selected, truncated)| finish(expected_bytes, selected, truncated))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BatchObservation {
        bytes: scanned,
        sha: format!("{:x}", digest.finalize()),
        lines: line,
        windows,
    })
}

fn finish(
    expected_bytes: u64,
    selected: Vec<u8>,
    truncated: bool,
) -> Result<WindowObservation, &'static str> {
    let text = match std::str::from_utf8(&selected) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&selected[..error.valid_up_to()]).map_err(|_| REFUSED)?
        }
        Err(_) => return Err(REFUSED),
    };
    // 1.3.0's streaming branch trims a dangling replacement marker even when
    // the selected window otherwise fit; its smaller-file branch only on clip.
    let selected = if truncated || expected_bytes >= RELEASE_STREAM_THRESHOLD {
        text.trim_end_matches('\u{fffd}')
    } else {
        text
    }
    .to_owned();
    Ok(WindowObservation {
        selected,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_windows_use_one_input_and_digest_even_when_they_overlap() {
        // An emoji straddles a read chunk; CRLF and EOF have different boundaries.
        let raw = format!("{}🦀\r\nold\r\nnew tail", "f".repeat(7 * CHUNK_BYTES - 1));
        let bytes = raw.as_bytes();
        let windows = [
            Window {
                start: 3,
                end: 3,
                bytes: 1000,
            },
            Window {
                start: 2,
                end: 3,
                bytes: 1000,
            },
            Window {
                start: 1,
                end: 1,
                bytes: CHUNK_BYTES - 1,
            },
        ];
        let mut cursor = std::io::Cursor::new(bytes);
        let rejected = scan_many(&mut cursor, bytes.len() as u64, &windows);
        assert!(rejected.is_err());
        assert_eq!(cursor.position(), 0);
        let windows = [
            windows[0],
            windows[1],
            Window {
                bytes: 1000,
                ..windows[2]
            },
        ];
        let result = scan_many(&mut cursor, bytes.len() as u64, &windows).unwrap();
        assert_eq!(cursor.position(), bytes.len() as u64);
        assert_eq!(result.sha, format!("{:x}", Sha256::digest(bytes)));
        assert_eq!(result.lines, 3);
        assert_eq!(result.bytes, bytes.len() as u64);
        #[cfg(feature = "single-window-scan")]
        {
            let single = scan(&mut raw.as_bytes(), bytes.len() as u64, windows[2]).unwrap();
            assert_eq!(single.sha, result.sha);
            assert_eq!(single.lines, result.lines);
            assert_eq!(single.bytes, result.bytes);
            assert_eq!(single.selected, result.windows[2].selected);
            assert_eq!(single.truncated, result.windows[2].truncated);
        }
        assert_eq!(result.windows[0].selected, "new tail");
        assert_eq!(result.windows[1].selected, "old\r\nnew tail");
        assert_eq!(result.windows[2].selected, "f".repeat(1000));
        assert!(result.windows[2].truncated);
    }
}
