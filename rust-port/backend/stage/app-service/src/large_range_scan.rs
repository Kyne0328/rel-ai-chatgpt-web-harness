//! Bounded line-window collection, validation and whole-file digest from one pre-admitted stable descriptor.
//! No file selection, path access, filesystem discovery, or MCP transport belongs here.
use sha2::{Digest, Sha256};
use std::io::Read;
pub(crate) const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const LEGACY_MAX_BYTES: u64 = 96 * 1024;
const RELEASE_STREAM_THRESHOLD: u64 = 512 * 1024;
const CHUNK_BYTES: usize = 16 * 1024;
const REFUSED: &str = "Large range denied or stable granted text unavailable.";
#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) bytes: usize,
}

pub(crate) struct Observation {
    pub(crate) bytes: u64,
    pub(crate) sha: String,
    pub(crate) lines: u64,
    pub(crate) selected: String,
    pub(crate) truncated: bool,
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
pub(crate) fn scan(
    input: &mut dyn Read,
    expected_bytes: u64,
    window: Window,
) -> Result<Observation, &'static str> {
    if !(LEGACY_MAX_BYTES + 1..=MAX_FILE_BYTES).contains(&expected_bytes) {
        return Err(REFUSED);
    }
    let mut buf = [0u8; CHUNK_BYTES + 3];
    let mut carry = 0;
    let mut scanned = 0;
    let mut line = 1;
    let mut digest = Sha256::new();
    let mut selected = Vec::with_capacity(window.bytes);
    let mut truncated = false;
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
                window.include(line, &chunk[start..=offset], &mut selected, &mut truncated);
                line += 1;
                start = offset + 1;
            }
        }
        window.include(line, &chunk[start..], &mut selected, &mut truncated);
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
    Ok(Observation {
        bytes: scanned,
        sha: format!("{:x}", digest.finalize()),
        lines: line,
        selected,
        truncated,
    })
}
