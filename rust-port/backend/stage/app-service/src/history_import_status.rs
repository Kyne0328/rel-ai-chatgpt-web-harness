//! Non-writing status of the released 1.3.0 legacy JSON import ledger.
//! A final catalog and an import-completion receipt are separate facts.
use crate::{history_events::HistoryReader, history_session::preflight};
use serde_json::{Value, json};
use std::{
    fs::{self, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

pub type Fault = &'static str;
const REFUSED: Fault = "history_import_snapshot_unavailable";
const INPUT: &str = "source.sqlite";
const ROOT_PREFIX: &str = "relai-history-import-fixture-";

#[derive(PartialEq, Eq)]
struct Stat {
    identity: (u64, u64, u32, u32, u64),
    length: u64,
    times: (i64, i64, i64, i64),
}

impl From<Metadata> for Stat {
    fn from(m: Metadata) -> Self {
        Self {
            identity: (m.dev(), m.ino(), m.uid(), m.mode(), m.nlink()),
            length: m.len(),
            times: (m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()),
        }
    }
}

fn stamp(root: &Path) -> Result<(Stat, Stat), Fault> {
    let tmp = Path::new("/tmp").canonicalize().map_err(|_| REFUSED)?;
    if root.parent() != Some(tmp.as_path())
        || !root
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|alias| alias.strip_prefix(ROOT_PREFIX))
            .is_some_and(|suffix| {
                (6..=96).contains(&suffix.len())
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    {
        return Err(REFUSED);
    }
    let dir = fs::symlink_metadata(root).map_err(|_| REFUSED)?;
    // SAFETY: geteuid takes no arguments.
    let owner = unsafe { libc::geteuid() };
    if !dir.is_dir()
        || dir.uid() != owner
        || dir.mode() & 0o7777 != 0o700
        || root.canonicalize().map_err(|_| REFUSED)? != root
    {
        return Err(REFUSED);
    }
    for reserved in [
        "source.sqlite-wal",
        "source.sqlite-shm",
        "source.sqlite-journal",
    ] {
        if !matches!(fs::symlink_metadata(root.join(reserved)), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return Err(REFUSED);
        }
    }
    let src = fs::symlink_metadata(root.join(INPUT)).map_err(|_| REFUSED)?;
    if !src.is_file() || src.uid() != owner || src.mode() & 0o7777 != 0o600 || src.nlink() != 1 {
        return Err(REFUSED);
    }
    Ok((dir.into(), src.into()))
}

// Only these two literal keys are read. Validate bounded ledger shape inside
// SQLite and return integers; a file, reason or recovery-copy value never
// leaves SQL and is never interpreted as a filesystem path.
const LEDGER: &str = r#"
SELECT
  (SELECT CASE value WHEN 'partial' THEN 1 WHEN '1' THEN 2 ELSE -1 END
   FROM state_meta WHERE key='task_history_legacy_migrated_v1'),
  (SELECT CASE
       WHEN length(CAST(ledger_row.value AS BLOB)) > 65536 OR json_valid(ledger_row.value) <> 1 THEN -1
       WHEN json_type(ledger_row.value) <> 'array' THEN -1
       WHEN json_array_length(ledger_row.value) > 128 THEN -1
       WHEN EXISTS (
         SELECT 1 FROM json_each(ledger_row.value) AS entry
         WHERE CASE
           WHEN entry.type <> 'object' THEN 1
           WHEN coalesce(json_type(entry.value,'$.file'),'') <> 'text'
             OR coalesce(json_type(entry.value,'$.reason'),'') <> 'text'
             OR coalesce(json_type(entry.value,'$.recoveryCopy'),'text') <> 'text'
               THEN 1
           WHEN length(CAST(json_extract(entry.value,'$.file') AS BLOB)) NOT BETWEEN 1 AND 1024
             OR length(CAST(json_extract(entry.value,'$.reason') AS BLOB)) NOT BETWEEN 1 AND 128
             OR coalesce(length(CAST(json_extract(entry.value,'$.recoveryCopy') AS BLOB)),0) > 1024
               THEN 1
           WHEN EXISTS (
             SELECT 1 FROM json_each(entry.value) AS field
             WHERE field.key NOT IN ('file','reason','recoveryCopy')
           ) THEN 1
           WHEN (SELECT count(*) FROM json_each(entry.value))
               <> 2 + (json_type(entry.value,'$.recoveryCopy') IS NOT NULL)
                 THEN 1
           ELSE 0 END
       ) THEN -1
       ELSE json_array_length(ledger_row.value) END
   FROM state_meta AS ledger_row WHERE ledger_row.key='task_history_legacy_recovery_v1')
"#;

fn output(marker: Option<i64>, rejected: Option<i64>) -> Value {
    let (state, count) = match (marker, rejected) {
        (None, None) => ("no_import_recorded", None),
        (Some(1), Some(count @ 1..=128)) => ("partial", Some(count)),
        (Some(2), Some(0)) => ("completion_recorded", Some(0)),
        _ => ("unavailable", None),
    };
    let mut result = json!({
        "contractVersion":1,"fixtureOnly":true,"readOnly":true,
        "legacyImport":state,"allLegacyRecordsVerified":false,
    });
    if let Some(count) = count {
        result["recordedRejectedCount"] = json!(count);
    }
    result
}

/// An explicitly provided disposable root, not a profile locator or an
/// importer. Completion means the snapshot records a completed import pass.
pub fn import_status(root: &Path) -> Result<Value, Fault> {
    let before = stamp(root)?;
    if preflight::preflight(root).map_err(|_| REFUSED)?["historyReadable"] != true {
        return Err(REFUSED);
    }
    let db = HistoryReader::open_snapshot(&root.join(INPUT)).map_err(|_| REFUSED)?;
    let read = db.0.unchecked_transaction().map_err(|_| REFUSED)?;
    let (marker, rejected) = read
        .query_row(LEDGER, [], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| REFUSED)?;
    drop(read);
    drop(db);
    if stamp(root)? != before {
        return Err(REFUSED);
    }
    Ok(output(marker, rejected))
}
