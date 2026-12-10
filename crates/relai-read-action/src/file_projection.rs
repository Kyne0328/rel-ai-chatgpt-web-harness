//! Canonical ordinary-file result metadata and edit advisory. Inputs describe
//! bytes already admitted/read by the caller. Nothing here selects a source,
//! opens a file, or authorizes the edit named by the advice.
use crate::ReadHint;
use relai_ordinary_read::LineRange;
use serde_json::{Value, json};

pub(crate) const GUIDANCE_LARGE_FILE_BYTES: usize = 8000;
pub(crate) const COMPACT_WRITE_HINT: &str = "Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite.";

#[derive(Clone, Copy)]
pub enum Guidance {
    Full,
    Compact,
    None,
}

#[derive(Clone, Copy)]
pub struct FileShape {
    pub bytes: u64,
    pub lines: u64,
    pub markers: u64,
}

/// Count LF and non-overlapping interpolation markers in one UTF-8 chunk.
/// Only a trailing unpaired dollar sign or brace may carry across chunks.
pub fn measure_chunk(data: &[u8], mut pending: u8) -> (u64, u64, u8) {
    let mut newlines = 0;
    let mut markers = 0;
    for &byte in data {
        newlines += u64::from(byte == b'\n');
        if byte == b'{' && matches!(pending, b'$' | b'{') {
            markers += 1;
            pending = 0;
        } else {
            pending = if matches!(byte, b'$' | b'{') { byte } else { 0 };
        }
    }
    (newlines, markers, pending)
}

impl FileShape {
    pub(crate) fn from_text(text: &str) -> Self {
        let (newlines, markers, _) = measure_chunk(text.as_bytes(), 0);
        Self {
            bytes: text.len() as u64,
            lines: newlines + u64::from(!text.is_empty()),
            markers,
        }
    }
}

/// The binders add the opaque path, raw digest and selected text. A portable
/// binder does not need to copy those identities into an advisory WASM instance.
pub fn metadata(
    bytes: u64,
    returned_bytes: u64,
    lines: u64,
    truncated: bool,
    range: Option<&LineRange>,
    tool: ReadHint,
) -> Value {
    let mut item = json!({
        "type":"file","bytes":bytes,"returnedBytes":returned_bytes,
        "lineCount":lines,"truncated":truncated
    });
    if let Some(range) = range {
        item["lineRange"] = json!(range);
    }
    if truncated {
        item["hint"] = json!(format!(
            "Content truncated. Re-call {} with startLine/endLine (file has {lines} lines).",
            tool.tool()
        ));
    }
    item
}

/// The extension is an opaque, lowercased suffix, not a filesystem path.
/// Secondary authority comes from admission, not the returned path spelling.
pub fn add_guidance(
    item: &mut Value,
    ext: &str,
    shape: Option<FileShape>,
    mode: Guidance,
    secondary: bool,
) {
    if matches!(mode, Guidance::None) {
        return;
    }
    if secondary {
        item["writeHint"] = json!(crate::sources::READ_ONLY);
        return;
    }
    let Some(FileShape {
        bytes: size,
        lines,
        markers,
    }) = shape
    else {
        return;
    };
    let source_like = matches!(
        ext,
        ".js"
            | ".jsx"
            | ".ts"
            | ".tsx"
            | ".mjs"
            | ".cjs"
            | ".dart"
            | ".py"
            | ".go"
            | ".rs"
            | ".java"
            | ".kt"
            | ".swift"
            | ".cs"
            | ".cpp"
            | ".c"
            | ".h"
            | ".hpp"
            | ".rb"
            | ".php"
            | ".css"
            | ".scss"
            | ".html"
            | ".xml"
            | ".yaml"
            | ".yml"
            | ".json"
            | ".md"
    );
    let mut reasons = Vec::new();
    if size >= GUIDANCE_LARGE_FILE_BYTES as u64 {
        reasons.push(format!("file is {size} bytes"));
    }
    if lines >= 180 {
        reasons.push(format!("file has {lines} lines"));
    }
    if source_like && (markers >= 4 || (markers >= 1 && size >= 4000)) {
        reasons.push(format!(
            "source contains dense template/interpolation syntax ({markers} markers)"
        ));
    }
    let affected = !reasons.is_empty();
    if matches!(mode, Guidance::Compact) {
        if affected {
            item["writeHint"] = json!(COMPACT_WRITE_HINT);
        }
        return;
    }
    let multi = json!({"recommendedMode":"apply-update","tool":"relai_edit",
        "reason":"Use relai_edit with updateText (or edits: [...]) when the change spans multiple files."});
    let shape =
        json!({"bytes":size,"lineCount":lines,"extension":ext,"interpolationMarkers":markers});
    // This static DTO mirrors the released advisory only. It never grants
    // access to, calls, or advertises the operation named in the advice.
    item["writeGuidance"] = if affected {
        json!({"recommendedMode":"exact-replace","tool":"relai_edit","fallbackMode":"direct-write","fallbackTool":"relai_edit",
            "alternatives":["direct-write","apply-update"],"fileShape":shape,"reasons":reasons,
            "useWhen":"Use for localized edits inside this existing file.","wholeFileReplacement":{
                "recommendedMode":"direct-write","tool":"relai_edit",
                "reason":"Pass complete content in one request when the whole file genuinely needs replacement; Rel.AI stages large content internally."},
            "multiFileChange":multi,
            "next":"Use exact current text for localized changes, direct content for unavoidable whole-file replacement, or updateText/edits for coordinated changes. Use explicit staged mode only after a client payload limit blocks a one-call edit."})
    } else {
        json!({"recommendedMode":"direct-write","tool":"relai_edit","fallbackMode":"exact-replace","fallbackTool":"relai_edit",
            "alternatives":["exact-replace","apply-update"],"fileShape":shape,"reasons":["normal-sized file"],
            "useWhen":"Use for complete replacement of this small or normal-sized file.","localizedEdit":{
                "recommendedMode":"exact-replace","tool":"relai_edit",
                "reason":"Use oldText/newText or replacements when only a small block changes."},
            "multiFileChange":multi,
            "next":"Use relai_edit with content for full-file replacement, or exact replacement fields for localized edits."})
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_and_line_observations_do_not_depend_on_chunking() {
        let text = concat!("$$$", "{{{{\n$x{{$", "{\r\n🦋");
        let full = FileShape::from_text(text);
        assert_eq!(
            (full.bytes, full.lines, full.markers),
            (text.len() as u64, 3, 4)
        );
        for cut in 0..=text.len() {
            let (a, m, pending) = measure_chunk(&text.as_bytes()[..cut], 0);
            let (b, n, _) = measure_chunk(&text.as_bytes()[cut..], pending);
            assert_eq!((a + b + 1, m + n), (full.lines, full.markers));
        }
    }
}
