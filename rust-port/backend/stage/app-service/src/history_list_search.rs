//! Literal filter of one already loaded, authorized task-name/ID page.
//! It reads no unshown search fields and never searches the history index.
use crate::{history_events::HistoryReader, history_session::preflight};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub type Fault = &'static str;
type Result<T> = std::result::Result<T, Fault>;
const INPUT: Fault = "invalid_history_list_search_request";
const FILE: Fault = "closed_history_snapshot_required";
const CHANGED: Fault = "history_list_search_capture_changed";
const CURSOR: Fault = "invalid_history_list_search_cursor";
const READ: Fault = "history_list_search_read_failed";
const MAX_DATABASE: u64 = 512 * 1024;
const DOMAIN: &[u8] = b"relai-history-list-capture-v1\0";

struct Query<'a> {
    workspace: &'a str,
    principal: &'a str,
    lower_term: String,
    limit: usize,
    max_response: usize,
    continuation: Option<(&'a str, &'a str)>,
}

impl<'a> Query<'a> {
    fn parse(input: &'a Value) -> Result<Self> {
        let obj = input.as_object().ok_or(INPUT)?;
        if !obj.keys().all(|k| {
            matches!(
                k.as_str(),
                "workspace"
                    | "principalFingerprint"
                    | "term"
                    | "limit"
                    | "maxResponseBytes"
                    | "cursor"
                    | "captureSeal"
            )
        }) {
            return Err(INPUT);
        }
        let workspace = input["workspace"]
            .as_str()
            .filter(|s| {
                (1..=80).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
            .ok_or(INPUT)?;
        let principal = input["principalFingerprint"]
            .as_str()
            .filter(|s| {
                s.len() == 43
                    && URL_SAFE_NO_PAD
                        .decode(s)
                        .is_ok_and(|bytes| bytes.len() == 32)
            })
            .ok_or(INPUT)?;
        let term = input["term"]
            .as_str()
            .filter(|s| s.len() <= 64 && s.bytes().all(|b| b == b' ' || b.is_ascii_graphic()))
            .map(str::trim_ascii)
            .filter(|s| !s.is_empty())
            .ok_or(INPUT)?;
        let number = |field, default, range: std::ops::RangeInclusive<u64>| {
            obj.get(field).map_or(Ok(default), |v| {
                v.as_u64()
                    .filter(|x| range.contains(x))
                    .map(|x| x as usize)
                    .ok_or(INPUT)
            })
        };
        let continuation = match (obj.get("cursor"), obj.get("captureSeal")) {
            (None, None) => None,
            (Some(cursor), Some(seal)) => Some((
                cursor
                    .as_str()
                    .filter(|c| (1..=2048).contains(&c.len()))
                    .ok_or(INPUT)?,
                seal.as_str()
                    .filter(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
                    })
                    .ok_or(INPUT)?,
            )),
            _ => return Err(INPUT),
        };
        Ok(Self {
            workspace,
            principal,
            lower_term: term.to_ascii_lowercase(),
            limit: number("limit", 8, 1..=8)?,
            max_response: number("maxResponseBytes", 4096, 2048..=8192)?,
            continuation,
        })
    }
}

fn times(m: &Metadata) -> [i64; 4] {
    [m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()]
}

fn identity(m: &Metadata) -> (u64, u64, u64, u32, u32, u64) {
    (m.dev(), m.ino(), m.len(), m.mode(), m.uid(), m.nlink())
}

fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    identity(before) == identity(after) && times(before) == times(after)
}

fn stamp(root: &Path) -> Result<String> {
    let directory = fs::symlink_metadata(root).map_err(|_| FILE)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o077 != 0 {
        return Err(FILE);
    }
    let path = root.join("source.sqlite");
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| FILE)?;
    let first = file.metadata().map_err(|_| FILE)?;
    if !first.is_file()
        || first.uid() != uid
        || first.mode() & 0o077 != 0
        || first.nlink() != 1
        || !(100..=MAX_DATABASE).contains(&first.len())
    {
        return Err(FILE);
    }

    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_DATABASE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| FILE)?;
    if bytes.len() as u64 != first.len()
        || !bytes.starts_with(b"SQLite format 3\0")
        || bytes[18..20] != [1, 1]
        || !unchanged(&first, &file.metadata().map_err(|_| FILE)?)
        || !unchanged(&first, &fs::symlink_metadata(&path).map_err(|_| FILE)?)
        || !unchanged(&directory, &fs::symlink_metadata(root).map_err(|_| FILE)?)
    {
        return Err(CHANGED);
    }
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    for n in [
        directory.dev(),
        directory.ino(),
        first.dev(),
        first.ino(),
        first.len(),
    ] {
        hash.update(n.to_be_bytes());
    }
    for t in times(&first) {
        hash.update(t.to_be_bytes());
    }
    hash.update(Sha256::digest(bytes));
    Ok(format!("{:x}", hash.finalize()))
}

fn positions(page: &Value, q: &Query<'_>) -> Result<Value> {
    if page["ok"] != true || page["kind"] != "tasks" || page["workspace"] != q.workspace {
        return Err(READ);
    }
    let tasks = page["tasks"]
        .as_array()
        .filter(|rows| rows.len() <= q.limit)
        .ok_or(READ)?;
    let older = page["hasMore"].as_bool().ok_or(READ)?;
    let mut indices = Vec::new();
    for (index, row) in tasks.iter().enumerate() {
        let id = row["work_id"].as_str().ok_or(READ)?;
        let title = row["title"].as_str().ok_or(READ)?;
        if row["workspace"] != q.workspace {
            return Err(READ);
        }
        // The UI joins these same visible fields before case-insensitive
        // substring filtering. Do not add objective or freeform hidden text.
        let searchable = format!("{id} {} {title}", q.workspace).to_lowercase();
        if searchable.contains(&q.lower_term) {
            indices.push(index);
        }
    }
    Ok(json!({
        "contractVersion":1,"fixtureOnly":true,"readOnly":true,"loadedOnly":true,
        "fields":["work_id","workspace","title"],"loadedRows":tasks.len(),
        "matchCount":indices.len(),"positions":indices,"olderRowsUnsearched":older,
    }))
}

/// Evaluate just the caller's loaded page from its closed, authorized fixture.
/// The capture seal is continuity for a trusted owner, not an access grant.
pub fn preview(root: &Path, input: &Value) -> Result<Value> {
    let query = Query::parse(input)?;
    if preflight::preflight(root).map_err(|_| FILE)?["historyReadable"] != true {
        return Err(FILE);
    }
    let before = stamp(root)?;
    if query.continuation.is_some_and(|(_, seal)| seal != before) {
        return Err(CHANGED);
    }
    let reader = HistoryReader::open_snapshot(&root.join("source.sqlite")).map_err(|_| FILE)?;
    let projected = reader
        .task_page(
            query.workspace,
            query.principal,
            query.limit,
            query.continuation.map(|(cursor, _)| cursor),
            Some(query.max_response),
        )
        .map_err(|error| {
            if error.to_string().starts_with("Invalid history cursor") {
                CURSOR
            } else {
                READ
            }
        });
    if stamp(root)? != before {
        return Err(CHANGED);
    }
    positions(&projected?, &query)
}
