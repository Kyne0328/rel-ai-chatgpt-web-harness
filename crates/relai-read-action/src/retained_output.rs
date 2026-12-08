//! Bounded projections of a retained execution log. Authorization, receipt lookup,
//! namespace pinning and the final recheck before disclosure belong to the host.
//! Neither the display alias nor the opaque reference is ever opened as a path.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustix::fs::{OFlags, fcntl_getfl};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    fs::{File, Metadata},
    os::unix::fs::{FileExt, MetadataExt},
};

const UNAVAILABLE: &str = "Retained output unavailable.";
const MIB: usize = 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const MAX_LINE: u64 = 10_000_000;
const BYTE_HINT: &str = "Continue relai_read with the same outputRef and byteOffset set to nextOffset. Decode base64 when invalidUtf8 is true for exact byte reconstruction.";

// Worst case: six JSON escape bytes per byte of selected line content, or in
// cursor mode three UTF-8 bytes per invalid input byte plus padded base64.
// Allow room for workspace, reference, counters, hints, and the wire wrapper.
const _: () = assert!(6 * MIB + 16 * 1024 < 8 * MIB && (6 + 4) * CHUNK + 16 * 1024 < 8 * MIB);

#[derive(Debug, Clone, Copy)]
pub enum RetainedSelection {
    Bytes {
        offset: u64,
    },
    Lines {
        start: Option<u64>,
        end: Option<u64>,
    },
}

/// Return the released Read structured body (not a second MCP envelope). The
/// caller supplies an already-admitted descriptor and its observed byte count.
/// Positional reads never disturb another owner's shared open-file cursor.
pub fn read_retained_output(
    file: &File,
    workspace: &str,
    output_ref: &str,
    bytes: u64,
    max_bytes: usize,
    selection: RetainedSelection,
) -> Result<Value, &'static str> {
    let suffix = output_ref.strip_prefix("spill_").ok_or(UNAVAILABLE)?;
    if !(20..=80).contains(&suffix.len())
        || !suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || workspace.is_empty() || workspace.len() > 1000 || matches!(workspace, "." | "..")
        || workspace.contains(['/', '\\', ':']) || workspace.chars().any(|c| c.is_control() ||
            matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || !(1_000..=10*MIB).contains(&max_bytes) { return Err(UNAVAILABLE); }
    match selection {
        RetainedSelection::Bytes { offset }
            if offset > (1_u64 << 53) - 1 || bytes > (32 * MIB) as u64 =>
        {
            return Err(UNAVAILABLE);
        }
        RetainedSelection::Lines { start, end }
            if bytes > (4 * MIB) as u64
                || max_bytes > MIB
                || end.is_some() && start.is_none()
                || !start
                    .into_iter()
                    .chain(end)
                    .all(|n| (1..=MAX_LINE).contains(&n))
                || matches!((start, end), (Some(a),Some(b)) if b<a) =>
        {
            return Err(UNAVAILABLE);
        }
        _ => {}
    }

    let flags = fcntl_getfl(file).map_err(|_| UNAVAILABLE)?;
    if flags & OFlags::RWMODE != OFlags::RDONLY || flags.contains(OFlags::PATH) {
        return Err(UNAVAILABLE);
    }
    let before = file.metadata().map_err(|_| UNAVAILABLE)?;
    if !before.is_file() || before.nlink() != 1 || before.len() != bytes {
        return Err(UNAVAILABLE);
    }

    let (mut item, truncated) = match selection {
        RetainedSelection::Bytes { offset } => {
            let offset = offset.min(bytes);
            let len = max_bytes.min(CHUNK).min((bytes - offset) as usize);
            let mut data = vec![0; len];
            file.read_exact_at(&mut data, offset)
                .map_err(|_| UNAVAILABLE)?;
            let content = String::from_utf8_lossy(&data);
            let invalid = matches!(content, Cow::Owned(_));
            let next = offset + len as u64;
            let truncated = next < bytes;
            let mut item = json!({"byteOffset":offset,"nextOffset":next,"returnedBytes":len,
                "truncated":truncated,"encoding":"utf8","content":content});
            if invalid {
                item["invalidUtf8"] = json!(true);
                item["base64"] = json!(STANDARD.encode(&data));
            }
            if truncated {
                item["hint"] = json!(BYTE_HINT);
            }
            (item, truncated)
        }
        RetainedSelection::Lines { start, end } => {
            let mut data = vec![0; bytes as usize];
            file.read_exact_at(&mut data, 0).map_err(|_| UNAVAILABLE)?;
            line_item(&data, start, end, max_bytes)
        }
    };
    let after = file.metadata().map_err(|_| UNAVAILABLE)?;
    if stamp(&before) != stamp(&after) {
        return Err(UNAVAILABLE);
    }
    item["type"] = json!("output");
    item["outputRef"] = json!(output_ref);
    item["bytes"] = json!(bytes);
    let mut payload = json!({"ok":true,"workspace":workspace,"items":[item],
        "skipped":[],"requestedCount":1,"returnedCount":1});
    if truncated {
        payload["truncated"] = json!(true);
    }
    Ok(payload)
}

fn stamp(m: &Metadata) -> (u64, u64, u32, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.mode(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

fn line_item(data: &[u8], start: Option<u64>, end: Option<u64>, budget: usize) -> (Value, bool) {
    // Count only LF. It cannot be part of a multibyte sequence, so decoding
    // exactly the selected raw range matches decoding before slicing in JS.
    let first = start.unwrap_or(1);
    let mut count = u64::from(!data.is_empty());
    let (mut from, mut to) = (0, data.len());
    for (i, &b) in data.iter().enumerate() {
        if b != b'\n' {
            continue;
        }
        count += 1;
        if count == first {
            from = i + 1;
        }
        if end.is_some_and(|n| n + 1 == count) {
            to = i + 1;
        }
    }
    let last = end.unwrap_or(count).min(count);
    let raw = if first > last { &[] } else { &data[from..to] };
    let decoded = String::from_utf8_lossy(raw);
    let truncated = decoded.len() > budget;
    let content = if truncated {
        // Node clips valid re-encoded UTF-8, decodes lossily, then removes
        // *all* trailing U+FFFD, including genuine replacements at the edge.
        decoded[..decoded.floor_char_boundary(budget)].trim_end_matches('\u{fffd}')
    } else {
        decoded.as_ref()
    };
    let mut item = json!({"lineCount":count,"returnedBytes":content.len(),"truncated":truncated,"content":content});
    if start.is_some() {
        item["lineRange"] = json!({"startLine":first,"endLine":if first>last { first-1 } else { last },"totalLines":count});
    }
    if truncated {
        item["hint"] = json!(format!(
            "Output spill truncated for this read. Re-call relai_read with outputRef plus startLine/endLine (spill has {count} lines), or byteOffset: 0 for bounded byte chunks."
        ));
    }
    (item, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        io::{Seek, SeekFrom},
    };
    const REFERENCE: &str = "spill_abcdefghijklmnopqrst";
    const BYTES: RetainedSelection = RetainedSelection::Bytes { offset: 0 };
    const ALL: RetainedSelection = RetainedSelection::Lines {
        start: None,
        end: None,
    };

    fn pinned(data: &[u8]) -> (tempfile::TempDir, File) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        fs::write(&path, data).unwrap();
        let file = File::open(path).unwrap();
        (dir, file)
    }
    fn read(f: &File, size: usize, max: usize, selection: RetainedSelection) -> Value {
        read_retained_output(f, "demo", REFERENCE, size as u64, max, selection).unwrap()
    }

    #[test]
    fn cursor_exact_boundary_split_and_clamped_eof_preserve_bytes_and_parent_cursor() {
        let mut data = vec![b'a'; CHUNK - 1];
        data.extend_from_slice("€".as_bytes());
        let (_d, mut f) = pinned(&data);
        f.seek(SeekFrom::Start(12)).unwrap();
        let first = read(&f, data.len(), 10 * MIB, BYTES);
        let a = &first["items"][0];
        assert_eq!(
            (a["nextOffset"].as_u64(), a["returnedBytes"].as_u64()),
            (Some(CHUNK as u64), Some(CHUNK as u64))
        );
        assert_eq!(a["invalidUtf8"], true);
        assert!(a["content"].as_str().unwrap().ends_with('\u{fffd}'));
        assert_eq!(a["hint"], BYTE_HINT);
        assert_eq!(first["truncated"], true);
        let last = read(
            &f,
            data.len(),
            1000,
            RetainedSelection::Bytes {
                offset: CHUNK as u64,
            },
        );
        let b = &last["items"][0];
        assert_eq!(b["content"], "��");
        assert!(last.get("truncated").is_none() && b.get("hint").is_none());
        let mut reconstructed = STANDARD.decode(a["base64"].as_str().unwrap()).unwrap();
        reconstructed.extend(STANDARD.decode(b["base64"].as_str().unwrap()).unwrap());
        assert_eq!(reconstructed, data);
        let eof = read(
            &f,
            data.len(),
            1000,
            RetainedSelection::Bytes {
                offset: (1_u64 << 53) - 1,
            },
        );
        assert_eq!(
            eof,
            json!({"ok":true,"workspace":"demo","items":[{
            "type":"output","outputRef":REFERENCE,"bytes":data.len(),"byteOffset":data.len(),
            "nextOffset":data.len(),"returnedBytes":0,"truncated":false,"content":"","encoding":"utf8"
        }],"skipped":[],"requestedCount":1,"returnedCount":1})
        );
        assert_eq!(f.stream_position().unwrap(), 12);
    }

    #[test]
    fn line_windows_keep_bom_crlf_trailing_empty_and_decode_invalid_bytes() {
        let data = b"\xef\xbb\xbfalpha\r\n\xff\0\n";
        let (_d, f) = pinned(data);
        let all = read(&f, data.len(), 1000, ALL);
        let a = &all["items"][0];
        assert_eq!(a["content"], "\u{feff}alpha\r\n�\0\n");
        assert_eq!(a["lineCount"], 3);
        assert_eq!(a["returnedBytes"], data.len() + 2);
        assert!(
            a.get("lineRange").is_none()
                && a.get("encoding").is_none()
                && a.get("base64").is_none()
        );
        for (s, e, expected, end) in [
            (1, 1, "\u{feff}alpha\r\n", 1),
            (2, 5, "�\0\n", 3),
            (3, 3, "", 3),
            (20, 21, "", 19),
        ] {
            let got = read(
                &f,
                data.len(),
                1000,
                RetainedSelection::Lines {
                    start: Some(s),
                    end: Some(e),
                },
            );
            assert_eq!(got["items"][0]["content"], expected);
            assert_eq!(
                got["items"][0]["lineRange"],
                json!({"startLine":s,"endLine":end,"totalLines":3})
            );
        }
        let valid_bom = "\u{feff}hello";
        let (_d, f) = pinned(valid_bom.as_bytes());
        let byte = read(&f, valid_bom.len(), 1000, BYTES);
        assert_eq!(byte["items"][0]["content"], valid_bom);
        assert!(byte["items"][0].get("invalidUtf8").is_none());
        let (_d, empty) = pinned(b"");
        let no_lines = read(
            &empty,
            0,
            1000,
            RetainedSelection::Lines {
                start: Some(1),
                end: None,
            },
        );
        assert_eq!(
            no_lines["items"][0]["lineRange"],
            json!({"startLine":1,"endLine":0,"totalLines":0})
        );
    }

    #[test]
    fn legacy_utf8_truncate_removes_real_replacement_at_partial_code_point_edge() {
        let data = format!("{}�🐝more\n", "a".repeat(996));
        let (_d, f) = pinned(data.as_bytes());
        let out = read(&f, data.len(), 1000, ALL);
        let a = &out["items"][0];
        assert_eq!(a["returnedBytes"], 996);
        assert_eq!(a["content"], "a".repeat(996));
        assert_eq!(out["truncated"], true);
        assert_eq!(
            a["hint"],
            "Output spill truncated for this read. Re-call relai_read with outputRef plus startLine/endLine (spill has 2 lines), or byteOffset: 0 for bounded byte chunks."
        );
    }

    #[test]
    fn invalid_shape_limits_size_fd_flags_and_link_count_refuse_without_bytes() {
        let (dir, f) = pinned(b"data");
        let invalid: &[(usize, RetainedSelection)] = &[
            (
                1000,
                RetainedSelection::Bytes {
                    offset: 1_u64 << 53,
                },
            ),
            (999, BYTES),
            (10 * MIB + 1, BYTES),
            (MIB + 1, ALL),
            (
                1000,
                RetainedSelection::Lines {
                    start: None,
                    end: Some(1),
                },
            ),
            (
                1000,
                RetainedSelection::Lines {
                    start: Some(2),
                    end: Some(1),
                },
            ),
            (
                1000,
                RetainedSelection::Lines {
                    start: Some(0),
                    end: None,
                },
            ),
            (
                1000,
                RetainedSelection::Lines {
                    start: Some(1),
                    end: Some(MAX_LINE + 1),
                },
            ),
        ];
        for &(max, sel) in invalid {
            assert!(read_retained_output(&f, "demo", REFERENCE, 4, max, sel).is_err());
        }
        assert!(read_retained_output(&f, "demo", REFERENCE, 3, 1000, BYTES).is_err());
        assert!(read_retained_output(&f, "unsafe/alias", REFERENCE, 4, 1000, BYTES).is_err());
        assert!(read_retained_output(&f, "demo", "not-an-output", 4, 1000, ALL).is_err());
        let p = dir.path().join("log");
        let writable = OpenOptions::new().read(true).write(true).open(&p).unwrap();
        assert!(read_retained_output(&writable, "demo", REFERENCE, 4, 1000, BYTES).is_err());
        writable.set_len((4 * MIB + 1) as u64).unwrap();
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (4 * MIB + 1) as u64, 1000, ALL).is_err()
        );
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (4 * MIB + 1) as u64, 1000, BYTES).is_ok()
        );
        writable.set_len((32 * MIB + 1) as u64).unwrap();
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (32 * MIB + 1) as u64, 1000, BYTES)
                .is_err()
        );
        writable.set_len(4).unwrap();
        fs::hard_link(&p, dir.path().join("elsewhere")).unwrap();
        assert!(read_retained_output(&f, "demo", REFERENCE, 4, 1000, ALL).is_err());
    }
}
