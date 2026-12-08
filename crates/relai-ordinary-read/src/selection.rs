//! Inclusive, LF-delimited Read windows over an already-admitted stream.
//! Carry only the current line and remaining response budget between chunks.
//! The same domain accepts decoded UTF-8 bytes or raw large-file bytes: the
//! published caller determines which encoding the byte budget applies to.
#[derive(Debug, PartialEq)]
pub struct Chunk {
    pub lines: u64,
    pub from: usize,
    pub len: usize,
    pub truncated: bool,
}

pub fn scan(
    raw: &[u8],
    previous_lines: u64,
    first: u64,
    last: Option<u64>,
    remaining: usize,
) -> Chunk {
    let mut lines = previous_lines.max(u64::from(!raw.is_empty()));
    let inside = |n| first <= n && last.is_none_or(|last| n <= last);
    let mut from = if inside(lines) { 0 } else { raw.len() };
    let mut to = if inside(lines) { raw.len() } else { from };
    for (i, byte) in raw.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        if last == Some(lines) {
            to = i + 1;
        }
        lines += 1;
        if lines == first {
            from = i + 1;
            to = raw.len();
        }
    }
    let selected = to.saturating_sub(from);
    Chunk {
        lines,
        from,
        len: remaining.min(selected),
        truncated: selected > remaining,
    }
}

pub fn displayed_end(first: u64, last: Option<u64>, total: u64) -> u64 {
    if first > total {
        first - 1
    } else {
        last.unwrap_or(total).min(total)
    }
}

// After byte clipping, stock Read removes every trailing replacement character,
// not only one introduced by an incomplete encoding. No trimming on a complete
// ordinary selection. Streaming large-file Read deliberately trims on all reads.
pub fn trim_tail<T: PartialEq>(units: &[T], replacement: T) -> usize {
    units
        .iter()
        .rev()
        .take_while(|unit| **unit == replacement)
        .count()
}
pub fn trim_utf8(text: &str) -> &str {
    let unit = char::REPLACEMENT_CHARACTER;
    let end = text
        .char_indices()
        .rev()
        .find(|(_, c)| *c != unit)
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_do_not_depend_on_chunking() {
        let raw = b"\na\r\n\xc3\xa9\n";
        for width in 1..=raw.len() {
            for first in 1..=6 {
                for last in first..=6 {
                    for budget in 0..=9 {
                        let flat = scan(raw, 0, first, Some(last), budget);
                        let (mut lines, mut data, mut clipped) = (0, Vec::new(), false);
                        for part in raw.chunks(width) {
                            let p = scan(part, lines, first, Some(last), budget - data.len());
                            lines = p.lines;
                            data.extend_from_slice(&part[p.from..p.from + p.len]);
                            clipped |= p.truncated;
                        }
                        assert_eq!(data, raw[flat.from..flat.from + flat.len]);
                        assert_eq!((lines, clipped), (4, flat.truncated));
                    }
                }
            }
        }
        assert_eq!(scan(b"", 0, 1, None, 0).lines, 0);
        assert_eq!(displayed_end(7, None, 3), 6);
    }
}
