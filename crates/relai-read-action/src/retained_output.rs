//! Bounded projections of a retained execution log. Authorization, receipt lookup,
//! namespace pinning and the final recheck before disclosure belong to the host.
//! Neither the display alias nor the opaque reference is ever opened as a path.
#[cfg(target_os = "linux")]
use crate::descriptor_observation::Observation;
use crate::retained_cursor::Plan;
use relai_ordinary_read::{Receipt, StreamText, render_installed_stream};
use serde_json::{Value, json};
#[cfg(target_os = "linux")]
use std::{fs::File, os::unix::fs::FileExt};
use std::{
    io::{self, Read},
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "Retained output unavailable.";
const MIB: usize = 1024 * 1024;
const MAX_SPILL_BYTES: u64 = 32 * MIB as u64;
const MAX_LINE: u64 = 10_000_000;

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

/// Open a retained output under the already-held runtime profile. The
/// namespace is derived from the scope the Work owner actually admitted,
/// or the established workspace/principal namespace for independent output.
/// `owner_id` is supplied only by that caller, never by the MCP arguments.
#[cfg(target_os = "linux")]
pub fn read_profile_retained_output(
    profile: &File,
    owner_id: &str,
    workspace: &str,
    output_ref: &str,
    max_bytes: usize,
    selection: RetainedSelection,
) -> Result<Value, &'static str> {
    let owner_key = retained_owner_key(owner_id, output_ref)?;
    crate::linux::observe_private_spill(profile, &owner_key, output_ref, |file, bytes| {
        read_retained_output(file, workspace, output_ref, bytes, max_bytes, selection)
            .map_err(io::Error::other)
    })
    .map_err(|_| UNAVAILABLE)
}

pub(super) fn retained_owner_key(owner_id: &str, output_ref: &str) -> Result<String, &'static str> {
    use sha2::{Digest, Sha256};

    if owner_id.is_empty() || owner_id.len() > 1200 || !valid_reference(output_ref) {
        return Err(UNAVAILABLE);
    }
    let mut key = format!("{:x}", Sha256::digest(owner_id.as_bytes()));
    key.truncate(32);
    Ok(key)
}

pub fn valid_reference(output_ref: &str) -> bool {
    output_ref.strip_prefix("spill_").is_some_and(|suffix| {
        (20..=80).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    })
}

/// Return the released Read structured body (not a second MCP envelope). The
/// caller supplies an already-admitted descriptor and its observed byte count.
/// Positional reads never disturb another owner's shared open-file cursor.
#[cfg(target_os = "linux")]
pub fn read_retained_output(
    file: &File,
    workspace: &str,
    output_ref: &str,
    bytes: u64,
    max_bytes: usize,
    selection: RetainedSelection,
) -> Result<Value, &'static str> {
    let observation = Observation::begin(file).ok_or(UNAVAILABLE)?;
    if observation.bytes() != bytes {
        return Err(UNAVAILABLE);
    }
    let response = render_observed_retained(
        workspace,
        output_ref,
        bytes,
        max_bytes,
        selection,
        |data, at| file.read_exact_at(data, at),
    )?;
    observation
        .unchanged()
        .then_some(response)
        .ok_or(UNAVAILABLE)
}

/// Render positions from one verified spill. The platform must already hold
/// its namespace and descriptor and recheck their identities before disclosure.
pub(super) fn render_observed_retained(
    workspace: &str,
    output_ref: &str,
    bytes: u64,
    max_bytes: usize,
    selection: RetainedSelection,
    mut read_at: impl FnMut(&mut [u8], u64) -> io::Result<()>,
) -> Result<Value, &'static str> {
    if bytes > MAX_SPILL_BYTES
        || !valid_reference(output_ref)
        || workspace.is_empty()
        || workspace.len() > 1000
        || matches!(workspace, "." | "..")
        || workspace.contains(['/', '\\', ':'])
        || workspace.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        || !(1_000..=10 * MIB).contains(&max_bytes)
    {
        return Err(UNAVAILABLE);
    }
    match selection {
        RetainedSelection::Bytes { offset } if offset > (1_u64 << 53) - 1 => {
            return Err(UNAVAILABLE);
        }
        RetainedSelection::Lines { start, end }
            if end.is_some() && start.is_none()
                || !start
                    .into_iter()
                    .chain(end)
                    .all(|n| (1..=MAX_LINE).contains(&n))
                || matches!((start, end), (Some(a), Some(b)) if b < a) =>
        {
            return Err(UNAVAILABLE);
        }
        _ => {}
    }

    let (mut item, truncated) = match selection {
        RetainedSelection::Bytes { offset } => {
            let plan = Plan::new(bytes, offset, max_bytes).ok_or(UNAVAILABLE)?;
            let mut data = vec![0; plan.length()];
            read_at(&mut data, plan.offset()).map_err(|_| UNAVAILABLE)?;
            return plan.finish(&data, Some(workspace), Some(output_ref));
        }
        RetainedSelection::Lines { start, end } => {
            let mut input = ObservedSpill {
                bytes,
                offset: 0,
                read_at,
            };
            // The installed lease also aborts at the earlier request
            // deadline. Synchronous/native callers have the same outer
            // monotonic ceiling as ordinary configured text.
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut selected = render_installed_stream(
                &mut input,
                bytes as usize,
                &[(start, end)],
                max_bytes,
                deadline,
                StreamText::Retained,
            )
            .map_err(|_| UNAVAILABLE)?;
            line_item(selected.pop().ok_or(UNAVAILABLE)?)
        }
    };
    item["type"] = json!("output");
    item["outputRef"] = json!(output_ref);
    item["bytes"] = json!(bytes);
    let mut payload = json!({"ok":true,"workspace":workspace,
        "skipped":[],"requestedCount":1,"returnedCount":1});
    payload["items"] = Value::Array(vec![item]);
    if truncated {
        payload["truncated"] = json!(true);
    }
    Ok(payload)
}

// A logical, bounded reader over exactly the already observed file bytes.
// Every real read is positional; the platform's final observation checks
// growth/replacement, including after consuming the last declared byte.
struct ObservedSpill<F> {
    bytes: u64,
    offset: u64,
    read_at: F,
}

impl<F: FnMut(&mut [u8], u64) -> io::Result<()>> Read for ObservedSpill<F> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        let n = data.len().min((self.bytes - self.offset) as usize);
        if n > 0 {
            (self.read_at)(&mut data[..n], self.offset)?;
            self.offset += n as u64;
        }
        Ok(n)
    }
}

fn line_item(receipt: Receipt) -> (Value, bool) {
    let count = receipt.line_count;
    let truncated = receipt.truncated;
    let mut item = json!({"lineCount":count,"returnedBytes":receipt.returned_bytes,
        "truncated":truncated});
    item["content"] = Value::String(receipt.content);
    if let Some(range) = receipt.line_range {
        item["lineRange"] = json!(range);
    }
    if truncated {
        item["hint"] = json!(format!(
            "Output spill truncated for this read. Re-call relai_read with outputRef plus startLine/endLine (spill has {count} lines), or byteOffset: 0 for bounded byte chunks."
        ));
    }
    (item, truncated)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::retained_cursor::HINT as BYTE_HINT;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::{
        fs::{self, OpenOptions},
        io::{Seek, SeekFrom},
    };
    const CHUNK: usize = 64 * 1024;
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
        let (_d, mut f) = pinned(data);
        f.seek(SeekFrom::Start(2)).unwrap();
        let all = read(&f, data.len(), 1000, ALL);
        assert_eq!(f.stream_position().unwrap(), 2);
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
            (10 * MIB + 1, ALL),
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
            read_retained_output(&f, "demo", REFERENCE, (4 * MIB + 1) as u64, 1000, ALL).is_ok()
        );
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (4 * MIB + 1) as u64, 1000, BYTES).is_ok()
        );
        writable.set_len((32 * MIB + 1) as u64).unwrap();
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (32 * MIB + 1) as u64, 1000, BYTES)
                .is_err()
        );
        assert!(
            read_retained_output(&f, "demo", REFERENCE, (32 * MIB + 1) as u64, 1000, ALL).is_err()
        );
        writable.set_len(4).unwrap();
        fs::hard_link(&p, dir.path().join("elsewhere")).unwrap();
        assert!(read_retained_output(&f, "demo", REFERENCE, 4, 1000, ALL).is_err());
    }
}
