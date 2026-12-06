//! Offline Unix-only upgrade of a *private closed copy*, never an in-place state cutover.
//! The caller owns the entire directory and must keep other programs out of it. Only the
//! exact known extension-5 catalog is accepted: unrecognized objects/triggers are not run.
use crate::history_events::HistoryReader;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fmt, fs,
    fs::{File, OpenOptions},
    io::{self, Read, Seek},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const MAX_INPUT: u64 = 32 * 1024 * 1024;
const MAX_OUTPUT: u64 = 128 * 1024 * 1024;
const KNOWN_CATALOG: &str = "705bc3906ede1d048ec7fbbfe244c8e851155b0bb005acf63a50c394d112d835";
const EXTENSION_6: &str = include_str!("history_sql/extension_6.sql");

#[derive(Debug)]
pub enum UpgradeError {
    Corrupt,
    Refused(&'static str),
    Io(io::Error),
    Sql(rusqlite::Error),
}
impl fmt::Display for UpgradeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Do not leak task payloads/SQL through a database diagnostic.
        match self {
            Self::Corrupt => f.write_str("Snapshot failed its SQLite integrity check."),
            Self::Refused(reason) => f.write_str(reason),
            Self::Io(err) => write!(f, "Snapshot I/O failed: {}", err.kind()),
            Self::Sql(_) => f.write_str("Snapshot SQL operation failed."),
        }
    }
}
impl Error for UpgradeError {}
impl From<io::Error> for UpgradeError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<rusqlite::Error> for UpgradeError {
    fn from(e: rusqlite::Error) -> Self {
        if matches!(
            e.sqlite_error_code(),
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        ) {
            Self::Corrupt
        } else {
            Self::Sql(e)
        }
    }
}
type Result<T> = std::result::Result<T, UpgradeError>;
use UpgradeError::Refused;

fn absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(Refused(
            "Expected an absent publication target and no SQLite sidecars.",
        )),
        Err(e) => Err(e.into()),
    }
}

fn no_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        absent(&path.with_file_name({
            let mut name = path
                .file_name()
                .expect("fixed snapshot filename")
                .to_os_string();
            name.push(suffix);
            name
        }))?;
    }
    Ok(())
}

fn private_directory(root: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(root)?;
    // SAFETY: geteuid has no preconditions.
    if !root.is_absolute()
        || root.canonicalize()? != root
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return Err(Refused(
            "Expected a caller-owned, private, canonical offline fixture directory.",
        ));
    }
    Ok(())
}

fn signature(meta: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u64) {
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.nlink(),
    )
}

fn copy_snapshot(src: &Path, dest: &mut File) -> Result<()> {
    no_sidecars(src)?;
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(src)?;
    let meta = input.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > MAX_INPUT
    {
        return Err(Refused(
            "Expected a private, singly linked, bounded regular snapshot.",
        ));
    }
    let mut header = [0; 20];
    match input.read_exact(&mut header) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(UpgradeError::Corrupt),
        Err(e) => return Err(e.into()),
    }
    if &header[..16] != b"SQLite format 3\0" {
        return Err(UpgradeError::Corrupt);
    }
    if header[18..20] != [1, 1] {
        return Err(Refused(
            "Only a closed rollback-journal snapshot is supported.",
        ));
    }
    input.rewind()?;
    let n = io::copy(&mut (&mut input).take(MAX_INPUT + 1), dest)?;
    no_sidecars(src)?;
    if n != meta.len() || signature(&meta) != signature(&fs::symlink_metadata(src)?) {
        return Err(Refused("Source snapshot changed during the copy."));
    }
    Ok(())
}

fn integrity(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("PRAGMA quick_check(1)")?;
    let mut rows = stmt.query([])?;
    let clean = rows
        .next()?
        .is_some_and(|r| r.get::<_, String>(0).is_ok_and(|v| v == "ok"));
    if !clean || rows.next()?.is_some() {
        return Err(UpgradeError::Corrupt);
    }
    Ok(())
}

fn verify_catalog(db: &Connection) -> Result<()> {
    let mut hash = Sha256::new();
    let mut stmt =
        db.prepare("SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for i in 0..4 {
            let value = row
                .get_ref(i)?
                .as_str()
                .map_err(|_| Refused("Non-text schema identifier."))?;
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
    }
    if format!("{:x}", hash.finalize()) != KNOWN_CATALOG {
        return Err(Refused(
            "Unrecognized extension-5 schema; no objects were migrated.",
        ));
    }
    Ok(())
}

fn upgrade_draft(path: &Path) -> Result<()> {
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA temp_store=FILE;")?;
    let pagesize: u64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    if !(512..=65536).contains(&pagesize) || !pagesize.is_power_of_two() {
        return Err(UpgradeError::Corrupt);
    }
    db.pragma_update(None, "max_page_count", MAX_OUTPUT / pagesize)?;
    // Verify catalog (without executing stored schema objects) before integrity scans can touch indexes.
    verify_catalog(&db)?;
    integrity(&db)?;
    let marker = |key: &str| -> rusqlite::Result<Option<String>> {
        db.query_row("SELECT value FROM state_meta WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()
    };
    let schema = marker("schema_version")?;
    let extension = marker("extension_schema_version")?;
    match (schema.as_deref(), extension.as_deref()) {
        (Some("2" | "5"), Some("5")) | (Some("5"), None) => (),
        _ => {
            return Err(Refused(
                "Expected compatibility schema 2/extension 5 or legacy schema 5.",
            ));
        }
    }
    // Only detected source corruption can opt into fallback. Failures after validation
    // (including bad staging media) must not choose an older backup.
    apply_projection(&mut db)
        .and_then(|()| integrity(&db))
        .map_err(|e| match e {
            UpgradeError::Corrupt => Refused("Staged result failed integrity verification."),
            other => other,
        })?;
    db.close()
        .map_err(|_| Refused("Could not close upgraded snapshot."))?;
    // Reopen the closed file through the real Rust history reader before publication.
    HistoryReader::open_snapshot(path)
        .map_err(|_| Refused("Upgraded history snapshot did not reopen."))?;
    Ok(())
}

fn apply_projection(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(EXTENSION_6)?;
    for (key, value) in [("schema_version", "2"), ("extension_schema_version", "6")] {
        tx.execute("INSERT INTO state_meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key,value])?;
    }
    let valid:bool=tx.query_row("SELECT
        (SELECT count(*) FROM task_history)=(SELECT count(*) FROM task_history_summaries)
        AND (SELECT bytes FROM task_history_storage_usage WHERE kind='history')=COALESCE((SELECT sum(length(CAST(payload AS BLOB))) FROM task_history),0)
        AND (SELECT bytes FROM task_history_storage_usage WHERE kind='events')=COALESCE((SELECT sum(length(CAST(payload AS BLOB))) FROM task_history_events),0)",
        [],|r|r.get(0))?;
    if !valid {
        return Err(Refused("Upgraded projections failed verification."));
    }
    tx.commit()?;
    Ok(())
}

fn stage_and_publish(root: &Path, source: &str) -> Result<()> {
    let staging = tempfile::Builder::new()
        .prefix(".history-upgrade-")
        .tempdir_in(root)?;
    let path = staging.path().join("working.sqlite");
    let mut draft = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    copy_snapshot(&root.join(source), &mut draft)?;
    upgrade_draft(&path)?;
    draft.sync_all()?;
    let target = root.join("upgraded.sqlite");
    no_sidecars(&target)?;
    // Atomic no-replace: hard-link to the complete file, never replace a caller's file.
    fs::hard_link(&path, &target)?;
    // Once linked, a sync error is *not* a failed migration eligible for recovery. The caller
    // may already see a complete result; never silently replace it or delete it.
    File::open(root)?.sync_all().map_err(|_| {
        Refused("Published the checked copy, but directory sync was not confirmed.")
    })?;
    Ok(())
}

/// Read only source.sqlite, or backup.sqlite when explicitly permitted and the primary is corrupt.
/// Publish upgraded.sqlite without replacing anything. The exact input files remain the backup.
/// Returns whether the separately supplied fallback was used.
pub fn upgrade_closed_snapshot(root: &Path, recover: bool) -> Result<bool> {
    private_directory(root)?;
    let target = root.join("upgraded.sqlite");
    absent(&target)?;
    no_sidecars(&target)?;
    match stage_and_publish(root, "source.sqlite") {
        Ok(()) => Ok(false),
        Err(UpgradeError::Corrupt) if recover => {
            stage_and_publish(root, "backup.sqlite")?;
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_second_marker_rolls_back_ddl_backfill_and_first_marker() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE task_history(id TEXT PRIMARY KEY, updated_at_ms INTEGER, payload TEXT);
          CREATE TABLE task_history_events(task_id TEXT, payload TEXT);
          CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT);
          INSERT INTO task_history VALUES('t',1,'{}');
          INSERT INTO state_meta VALUES('schema_version','5');
          CREATE TRIGGER reject_second_marker BEFORE INSERT ON state_meta WHEN NEW.key='extension_schema_version'
          BEGIN SELECT RAISE(ABORT,'simulated failure after backfill'); END;").unwrap();
        let err = apply_projection(&mut db).unwrap_err();
        assert!(
            matches!(err, UpgradeError::Sql(ref e) if e.to_string().contains("simulated failure after backfill"))
        );
        assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name LIKE 'task_history_summar%' OR name='task_history_storage_usage'",[],|r|r.get::<_,u32>(0)).unwrap(),0);
        assert_eq!(
            db.query_row(
                "SELECT value FROM state_meta WHERE key='schema_version'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "5"
        );
        assert_eq!(
            db.query_row("SELECT payload FROM task_history", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "{}"
        );
        db.execute_batch("DROP TRIGGER reject_second_marker")
            .unwrap();
        apply_projection(&mut db).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM task_history_summaries", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
    }
}
