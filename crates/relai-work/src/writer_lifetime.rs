//! Exclusion of *participating* live Node producers. This does not adopt a
//! writer epoch, attest a clean drain, or authorize any live Work mutation.
use relai_config_domain::storage::{open_directory, owner};
use rusqlite::{Connection, Error, OpenFlags, ffi};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

const SLOT: &str = "work-writer-lifetime-v1.sqlite";
const UNAVAILABLE: &str = "WORK_WRITER_COHORT_UNAVAILABLE";
const BUSY: &str = "WORK_WRITER_COHORT_BUSY";
fn id(info: &Metadata) -> (u64, u64) {
    (info.dev(), info.ino())
}
fn sql_error(err: Error) -> &'static str {
    if err
        .sqlite_error()
        .is_some_and(|code| code.extended_code & 255 == ffi::SQLITE_BUSY)
    {
        BUSY
    } else {
        UNAVAILABLE
    }
}
fn slot_at(state: &File) -> Result<(u64, u64), &'static str> {
    let parent = state.metadata().map_err(|_| UNAVAILABLE)?;
    if !parent.is_dir() || parent.uid() != owner() || parent.mode() & 0o022 != 0 {
        return Err(UNAVAILABLE);
    }
    let anchor = PathBuf::from(format!("/proc/self/fd/{}", state.as_raw_fd()));
    // Stat only. A raw open/close of the lock inode can drop the process's
    // POSIX locks. SQLite must manage the lifetime of every handle to it.
    let m = fs::symlink_metadata(anchor.join(SLOT)).map_err(|_| UNAVAILABLE)?;
    if !m.is_file()
        || m.uid() != owner()
        || m.mode() & 0o022 != 0
        || m.nlink() != 1
        || m.dev() != parent.dev()
        || m.len() != 0
    {
        return Err(UNAVAILABLE);
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(anchor.join(format!("{SLOT}{suffix}"))) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err(UNAVAILABLE),
        }
    }
    Ok(id(&m))
}

/// Owns only the exclusive OS transaction on the empty coordination file.
/// There is deliberately no accessor for the connection or a Work writer.
pub struct WorkWriterExclusion {
    db: Connection,
    state: File,
    path: PathBuf,
    slot: (u64, u64),
}
impl WorkWriterExclusion {
    /// A successor may try a gate established by a compatible Node cohort;
    /// it cannot initialize a slot or operate on the actual Work database.
    pub fn try_existing(state: &File, path: &Path) -> Result<Self, &'static str> {
        let current = open_directory(path).map_err(|_| UNAVAILABLE)?;
        if id(&state.metadata().map_err(|_| UNAVAILABLE)?)
            != id(&current.metadata().map_err(|_| UNAVAILABLE)?)
        {
            return Err(UNAVAILABLE);
        }
        let slot = slot_at(&current)?;
        let db = Connection::open_with_flags(
            path.join(SLOT),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(sql_error)?;
        db.busy_timeout(Duration::ZERO).map_err(sql_error)?;
        db.pragma_update(None, "trusted_schema", false)
            .map_err(sql_error)?;
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .map_err(sql_error)?;
        if mode != "delete" {
            return Err(UNAVAILABLE);
        }
        // MEMORY is connection-local rollback mode, not WAL. BEGIN EXCLUSIVE
        // in DELETE mode would create an on-disk journal even with no writes.
        let mode: String = db
            .query_row("PRAGMA main.journal_mode=MEMORY", [], |r| r.get(0))
            .map_err(sql_error)?;
        if mode != "memory" {
            return Err(UNAVAILABLE);
        }
        db.execute_batch("BEGIN EXCLUSIVE").map_err(sql_error)?;
        let objects: i64 = db
            .query_row("SELECT count(*) FROM main.sqlite_schema", [], |r| r.get(0))
            .map_err(sql_error)?;
        if objects != 0 {
            return Err(UNAVAILABLE);
        }
        let held = Self {
            db,
            state: current,
            path: path.to_owned(),
            slot,
        };
        held.verify()?;
        Ok(held)
    }
    /// Recheck before and after an eventual separately authorized effect.
    pub fn verify(&self) -> Result<(), &'static str> {
        let current = open_directory(&self.path).map_err(|_| UNAVAILABLE)?;
        if self.db.is_autocommit()
            || id(&self.state.metadata().map_err(|_| UNAVAILABLE)?)
                != id(&current.metadata().map_err(|_| UNAVAILABLE)?)
            || slot_at(&current)? != self.slot
        {
            return Err(UNAVAILABLE);
        }
        let mut moved = -1_i32;
        // SAFETY: the connection stays alive, and HAS_MOVED fills one int.
        let status = unsafe {
            ffi::sqlite3_file_control(
                self.db.handle(),
                c"main".as_ptr(),
                ffi::SQLITE_FCNTL_HAS_MOVED,
                (&mut moved as *mut i32).cast(),
            )
        };
        if status != ffi::SQLITE_OK || moved != 0 {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
