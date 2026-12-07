//! Bounded presentation of already-admitted ordinary review material. This
//! crate cannot discover, authorize or open any path, or perform a Git action.
#![forbid(unsafe_code)]

use std::fmt::{self, Write};

pub const MAX_DIFF_BYTES: usize = 5 * 1024 * 1024;
pub const BUDGET_EXHAUSTED: &str =
    "\n[rel-ai-mcp untracked diff truncated: output budget exhausted]\n";
const MIN_UNTRACKED_BYTES: usize = 256;
const MAX_DISPLAY_UNITS: usize = 512;
const BINARY_SAMPLE_BYTES: usize = 8000;
const OMITTED: &str = "\n[rel-ai-mcp: untracked file content unavailable]\n";
const PREFIX_ONLY: &str = "[rel-ai-mcp untracked diff truncated: bounded file prefix only]\n";
const REPLACEMENT: char = '\u{fffd}';
const REPLACEMENTS: [u8; 3072] = {
    let mut block = [0; 3072];
    let mut i = 0;
    while i < block.len() {
        block[i] = 0xef;
        block[i + 1] = 0xbf;
        block[i + 2] = 0xbd;
        i += 3;
    }
    block
};

/// Already admitted text for the patch header. This size/shape witness is not
/// a filesystem path or permission to access one. Embedded CR/LF is retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayLabel<'a>(&'a str);
impl<'a> DisplayLabel<'a> {
    pub fn new(text: &'a str) -> Option<Self> {
        (!text.is_empty()
            && text.len() <= MAX_DISPLAY_UNITS * 3
            && !text.as_bytes().contains(&0)
            && text.encode_utf16().count() <= MAX_DISPLAY_UNITS)
            .then_some(Self(text))
    }

    fn header_bytes(self) -> usize {
        "\ndiff --git a/ b/\nnew file mode 100644\n".len() + self.0.len() * 2
    }
}

/// The integer byte offset and the original bounded decimal marker label are
/// separate because the public host accepts fractional maxBytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewLimit<'a> {
    bytes: usize,
    label: Option<&'a str>,
}
impl ReviewLimit<'static> {
    pub fn integer(bytes: usize) -> Option<Self> {
        (bytes <= MAX_DIFF_BYTES).then_some(Self { bytes, label: None })
    }
}
impl<'a> ReviewLimit<'a> {
    /// Accept canonical nonnegative decimal notation only. The integer part
    /// must exactly equal the usable byte offset; never interpolate arbitrary
    /// user text or reformat the fractional marker through floating point.
    pub fn decimal(bytes: usize, label: &'a str) -> Option<Self> {
        if label.is_empty()
            || label.len() > 24
            || bytes > MAX_DIFF_BYTES
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return None;
        }
        let (whole, fraction) = label
            .split_once('.')
            .map_or((label, None), |(a, b)| (a, Some(b)));
        if whole.is_empty()
            || (whole.len() > 1 && whole.starts_with('0'))
            || whole.parse::<usize>().ok()? != bytes
            || fraction.is_some_and(|part| {
                bytes == MAX_DIFF_BYTES
                    || part.is_empty()
                    || part.ends_with('0')
                    || !part.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return None;
        }
        Some(Self {
            bytes,
            label: Some(label),
        })
    }
}

/// The note itself is outside the stock byte cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TruncationMarker<'a>(ReviewLimit<'a>);
impl fmt::Display for TruncationMarker<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\n[rel-ai-mcp diff truncated at ")?;
        if let Some(label) = self.0.label {
            f.write_str(label)?;
        } else {
            write!(f, "{}", self.0.bytes)?;
        }
        f.write_str(" bytes]")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Clip<'text, 'cap> {
    pub prefix: &'text str,
    pub marker: Option<TruncationMarker<'cap>>,
}

/// Keep the original well-formed text if it fits. Otherwise borrow the
/// complete UTF-8 prefix and discard trailing replacement characters, both
/// literal and those that stock decoding would add for an incomplete scalar.
pub fn clip_text<'text, 'cap>(text: &'text str, limit: ReviewLimit<'cap>) -> Clip<'text, 'cap> {
    if text.len() <= limit.bytes {
        return Clip {
            prefix: text,
            marker: None,
        };
    }
    clipped_prefix(&text[..text.floor_char_boundary(limit.bytes)], limit)
}

/// The host already observed that the whole text does not fit. It encoded
/// only the complete UTF-8 prefix that fits (up to three displaced bytes for
/// the next scalar). Preserve that distinction even when the prefix fits.
pub fn clip_prefix<'text, 'cap>(
    prefix: &'text str,
    limit: ReviewLimit<'cap>,
) -> Option<Clip<'text, 'cap>> {
    (limit.bytes.checked_sub(prefix.len())? <= 3).then(|| clipped_prefix(prefix, limit))
}

fn clipped_prefix<'text, 'cap>(prefix: &'text str, limit: ReviewLimit<'cap>) -> Clip<'text, 'cap> {
    Clip {
        prefix: prefix.trim_end_matches(REPLACEMENT),
        marker: Some(TruncationMarker(limit)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UntrackedStep {
    Exhausted,
    Read(UntrackedBudget),
}

/// Call only when another admitted candidate exists, before resolving or
/// opening it. With no candidates, no exhaustion marker is emitted.
pub fn next_untracked(remaining: usize) -> Option<UntrackedStep> {
    if remaining > MAX_DIFF_BYTES {
        None
    } else if remaining < MIN_UNTRACKED_BYTES {
        Some(UntrackedStep::Exhausted)
    } else {
        Some(UntrackedStep::Read(UntrackedBudget(remaining)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UntrackedBudget(usize);

#[derive(Debug, Clone, Copy)]
pub enum Untracked<'a> {
    Captured {
        label: DisplayLabel<'a>,
        bytes: &'a [u8],
        incomplete: bool,
    },
    /// Keep host/OS diagnostics and the failed path out of the text.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rendered {
    /// Actual output bytes, including any marker outside the byte cap.
    pub bytes: usize,
    pub truncated: bool,
    pub read_omitted: bool,
}

impl UntrackedBudget {
    /// The host obtains at most this many bytes from its already admitted
    /// descriptor, separately limited by the observed file size.
    pub fn prefix_ceiling(self, label: DisplayLabel<'_>) -> usize {
        self.0
            .saturating_sub(label.header_bytes() + MIN_UNTRACKED_BYTES)
            / 2
    }

    /// Consume only the borrowed captured prefix. No input-sized normalized
    /// string or line vector is built, and over-ceiling input emits nothing.
    pub fn render(self, source: Untracked<'_>, emit: impl FnMut(&str)) -> Option<Rendered> {
        let mut stream = BoundedStream::new(self.0, emit);
        let (incomplete, read_omitted) = match source {
            Untracked::Captured {
                label,
                bytes,
                incomplete,
            } => {
                if bytes.len() > self.prefix_ceiling(label) {
                    return None;
                }
                write!(
                    stream,
                    "\ndiff --git a/{0} b/{0}\nnew file mode 100644\n",
                    label.0
                )
                .ok()?;
                if bytes
                    .iter()
                    .take(BINARY_SAMPLE_BYTES)
                    .any(|&byte| byte == 0)
                {
                    writeln!(stream, "Binary files /dev/null and b/{} differ", label.0).ok()?;
                } else {
                    write_text(&mut stream, bytes, label).ok()?;
                }
                if incomplete {
                    stream.push(PREFIX_ONLY);
                }
                (incomplete, false)
            }
            Untracked::Unavailable => {
                stream.push(OMITTED);
                (false, true)
            }
        };
        Some(stream.finish(incomplete, read_omitted))
    }
}

fn scalars(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    bytes.utf8_chunks().flat_map(|chunk| {
        chunk
            .valid()
            .chars()
            .chain((!chunk.invalid().is_empty()).then_some(REPLACEMENT))
    })
}

fn write_text(out: &mut impl Write, bytes: &[u8], label: DisplayLabel<'_>) -> fmt::Result {
    // Counting LF before CRLF normalization is equivalent: normalization
    // removes CR but preserves each LF. Track the last nonreplacement scalar
    // so both literal and decoder-generated terminal U+FFFD are discarded.
    let mut lf = 0;
    let mut kept = 0;
    let mut lines = 0;
    for (i, scalar) in scalars(bytes).enumerate() {
        if scalar == '\n' {
            lf += 1;
        }
        if scalar != REPLACEMENT {
            kept = i + 1;
            lines = lf + usize::from(scalar != '\n');
        }
    }
    // Stock joins a final empty element; the fixture writes the same LF.
    writeln!(
        out,
        "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{lines} @@",
        label.0
    )?;
    if kept == 0 {
        return Ok(());
    }

    let mut chars = scalars(bytes).take(kept).peekable();
    let mut buffer = [0_u8; 4096];
    let mut size = 0;
    let mut line_start = true;
    while let Some(mut scalar) = chars.next() {
        if scalar == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
            scalar = '\n';
        }
        if size > buffer.len() - 5 {
            flush(out, &buffer[..size])?;
            size = 0;
        }
        if line_start {
            buffer[size] = b'+';
            size += 1;
        }
        size += scalar.encode_utf8(&mut buffer[size..]).len();
        line_start = scalar == '\n';
    }
    if !line_start {
        if size == buffer.len() {
            flush(out, &buffer)?;
            size = 0;
        }
        buffer[size] = b'\n';
        size += 1;
    }
    flush(out, &buffer[..size])
}

fn flush(out: &mut impl Write, chunk: &[u8]) -> fmt::Result {
    out.write_str(std::str::from_utf8(chunk).map_err(|_| fmt::Error)?)
}

/// Delay only a count of terminal U+FFFD characters, not their bytes.
/// This lets clipping trim them across chunks without buffering content.
struct BoundedStream<F> {
    cap: usize,
    remaining: usize,
    pending: usize,
    written: usize,
    clipped: bool,
    emit: F,
}
impl<F: FnMut(&str)> BoundedStream<F> {
    fn new(cap: usize, emit: F) -> Self {
        Self {
            cap,
            remaining: cap,
            pending: 0,
            written: 0,
            clipped: false,
            emit,
        }
    }

    fn push(&mut self, text: &str) {
        if self.clipped || text.is_empty() {
            return;
        }
        let end = text.floor_char_boundary(text.len().min(self.remaining));
        self.remaining -= end;
        let head = &text[..end];
        let through = head.trim_end_matches(REPLACEMENT);
        if !through.is_empty() {
            self.flush_pending();
            self.raw(through);
        }
        self.pending += (head.len() - through.len()) / REPLACEMENT.len_utf8();
        self.clipped = end != text.len();
    }

    fn raw(&mut self, text: &str) {
        (self.emit)(text);
        self.written += text.len();
    }

    fn flush_pending(&mut self) {
        while self.pending > 0 {
            let take = (self.pending * REPLACEMENT.len_utf8()).min(REPLACEMENTS.len());
            self.raw(
                std::str::from_utf8(&REPLACEMENTS[..take]).expect("fixed UTF-8 replacement block"),
            );
            self.pending -= take / REPLACEMENT.len_utf8();
        }
    }

    fn finish(mut self, incomplete: bool, read_omitted: bool) -> Rendered {
        let truncated = incomplete || self.clipped;
        if self.clipped {
            let limit = ReviewLimit {
                bytes: self.cap,
                label: None,
            };
            let _ = write!(Raw(&mut self), "{}", TruncationMarker(limit));
        } else {
            self.flush_pending();
        }
        Rendered {
            bytes: self.written,
            truncated,
            read_omitted,
        }
    }
}
impl<F: FnMut(&str)> Write for BoundedStream<F> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text);
        Ok(())
    }
}

struct Raw<'a, F>(&'a mut BoundedStream<F>);
impl<F: FnMut(&str)> Write for Raw<'_, F> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.raw(text);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
