//! Existing-only Windows side of the v2 Work producer lifetime.
//! The separate empty file coordinates participants; it is not a writer,
//! epoch enrollment, profile publisher, or acknowledgement of a clean drain.
use crate::read_authority::live_windows::{
    Identity, Slot, identity, sqlite_main_identity, sqlite_win32_file_uri,
};
use relai_config_domain::PinnedWindowsDirectory;
use rusqlite::{Connection, Error, OpenFlags, ffi};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::windows::io::AsRawHandle,
    path::Path,
    ptr::{NonNull, null_mut},
};

const SLOT: &str = "work-writer-lifetime-v1.sqlite";
const DATABASE: &str = "durable-state.sqlite";
/// Two fixed leaves for the private Windows first-run staging owner.
pub const WINDOWS_FRESH_WORK_SLOT_NAME: &str = SLOT;
pub const WINDOWS_FRESH_WORK_DATABASE_NAME: &str = fresh_schema::STAGE;
const UNAVAILABLE: &str = "WORK_WRITER_COHORT_UNAVAILABLE";
const BUSY: &str = "WORK_WRITER_COHORT_BUSY";

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
enum Mode {
    Producer,
    Exclusion,
}

impl Mode {
    fn lock(self) -> i32 {
        match self {
            Self::Producer => ffi::SQLITE_LOCK_SHARED,
            Self::Exclusion => ffi::SQLITE_LOCK_EXCLUSIVE,
        }
    }
}

fn reject_sql(code: i32) -> &'static str {
    if code & 255 == ffi::SQLITE_BUSY {
        BUSY
    } else {
        UNAVAILABLE
    }
}

fn sql_error(error: Error) -> &'static str {
    error
        .sqlite_error()
        .map_or(UNAVAILABLE, |e| reject_sql(e.extended_code))
}

fn raw_file(db: &Connection) -> Result<NonNull<ffi::sqlite3_file>> {
    let mut file: *mut ffi::sqlite3_file = null_mut();
    // SAFETY: The private connection is live; SQLite writes only this
    // sqlite3_file pointer. Ownership remains with the connection.
    let result = unsafe {
        ffi::sqlite3_file_control(
            db.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            (&mut file as *mut *mut ffi::sqlite3_file).cast(),
        )
    };
    if result != ffi::SQLITE_OK {
        return Err(reject_sql(result));
    }
    NonNull::new(file).ok_or(UNAVAILABLE)
}

fn checked_slot(state: &Path, volume: u64) -> Result<Slot> {
    let slot = Slot::open(state, SLOT, volume).map_err(|_| UNAVAILABLE)?;
    if slot.file.metadata().map_err(|_| UNAVAILABLE)?.len() != 0 {
        return Err(UNAVAILABLE);
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(state.join(format!("{SLOT}{suffix}"))) {
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            _ => return Err(UNAVAILABLE),
        }
    }
    Ok(slot)
}

/// The private SQLite connection uses only the existing Win32 VFS lock
/// protocol, not its pager or any SQL statements. Even a raced sidecar name
/// cannot make this guard create, recover, or process a rollback journal.
struct SlotLock {
    db: Connection,
    file: NonNull<ffi::sqlite3_file>,
    unlock: unsafe extern "C" fn(*mut ffi::sqlite3_file, i32) -> i32,
}

impl SlotLock {
    fn acquire(path: &Path, expected: &Identity, mode: Mode) -> Result<Self> {
        let (flags, uri_mode) = match mode {
            Mode::Producer => (OpenFlags::SQLITE_OPEN_READ_ONLY, "ro"),
            Mode::Exclusion => (OpenFlags::SQLITE_OPEN_READ_WRITE, "rw"),
        };
        let uri = sqlite_win32_file_uri(path).map_err(|_| UNAVAILABLE)?;
        let db = Connection::open_with_flags_and_vfs(
            format!("{uri}?mode={uri_mode}"),
            flags | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            "win32-longpath",
        )
        .map_err(sql_error)?;
        if &sqlite_main_identity(&db).map_err(|_| UNAVAILABLE)? != expected {
            return Err(UNAVAILABLE);
        }
        let file = raw_file(&db)?;
        // SAFETY: SQLite owns this non-null result of FILE_POINTER. The VFS
        // method table and file are valid while this private connection lives.
        let methods = unsafe { file.as_ref().pMethods.as_ref() }.ok_or(UNAVAILABLE)?;
        let lock = methods.xLock.ok_or(UNAVAILABLE)?;
        let unlock = methods.xUnlock.ok_or(UNAVAILABLE)?;
        // Construct the owner before acquiring a partial lock, so every
        // failure during SHARED/RESERVED/EXCLUSIVE runs the same unlock.
        let held = Self { db, file, unlock };
        let levels = [
            ffi::SQLITE_LOCK_SHARED,
            ffi::SQLITE_LOCK_RESERVED,
            ffi::SQLITE_LOCK_EXCLUSIVE,
        ];
        let count = match mode {
            Mode::Producer => 1,
            Mode::Exclusion => 3,
        };
        for &level in &levels[..count] {
            // SAFETY: The private VFS file is attached to the live connection.
            // We never submit SQL on this connection, and no concurrent call
            // can use it. These are SQLite's documented VFS lock transitions.
            let code = unsafe { lock(held.file.as_ptr(), level) };
            if code != ffi::SQLITE_OK {
                return Err(reject_sql(code));
            }
        }
        held.verify(expected, mode)?;
        Ok(held)
    }

    fn verify(&self, expected: &Identity, mode: Mode) -> Result<()> {
        if !self.db.is_autocommit()
            || raw_file(&self.db)? != self.file
            || &sqlite_main_identity(&self.db).map_err(|_| UNAVAILABLE)? != expected
        {
            return Err(UNAVAILABLE);
        }
        let mut lock = ffi::SQLITE_LOCK_NONE;
        // SAFETY: This Win32 VFS control stores an int; no SQL or effects.
        let status = unsafe {
            ffi::sqlite3_file_control(
                self.db.handle(),
                c"main".as_ptr(),
                ffi::SQLITE_FCNTL_LOCKSTATE,
                (&mut lock as *mut i32).cast(),
            )
        };
        if status != ffi::SQLITE_OK || lock != mode.lock() {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

impl Drop for SlotLock {
    fn drop(&mut self) {
        // SAFETY: No other owner can access the private VFS file. Unlock
        // even after a partial acquisition; closing the owned connection
        // immediately afterwards also closes its OS handle.
        unsafe { (self.unlock)(self.file.as_ptr(), ffi::SQLITE_LOCK_NONE) };
    }
}

/// A scoped exact profile + SQLite lifetime, not a generation or a
/// database write capability. The actual file handles never escape.
pub struct WorkWriterLifetime<'profile> {
    lock: SlotLock,
    slot: Slot,
    directory: &'profile File,
    state: &'profile Path,
    directory_id: Identity,
    mode: Mode,
}

impl WorkWriterLifetime<'_> {
    pub fn verify(&self) -> Result<()> {
        PinnedWindowsDirectory::check_owned_file(self.directory).map_err(|_| UNAVAILABLE)?;
        PinnedWindowsDirectory::check_owned_file(&self.slot.file).map_err(|_| UNAVAILABLE)?;
        if identity(self.directory.as_raw_handle(), true).map_err(|_| UNAVAILABLE)?
            != self.directory_id
            || identity(self.slot.file.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?
                != self.slot.identity
            || self.slot.file.metadata().map_err(|_| UNAVAILABLE)?.len() != 0
            || checked_slot(self.state, self.directory_id.0)?.identity != self.slot.identity
        {
            return Err(UNAVAILABLE);
        }
        self.lock.verify(&self.slot.identity, self.mode)
    }

    /// Derive the existing v2 epoch's two decimal identity fields from
    /// the actual SQLite main handle and the held profile's exact existing
    /// database. This returns identity evidence, not a member or an epoch.
    /// The caller must recheck it against its admitted generation.
    pub fn verified_database_identity(&self, db: &Connection) -> Result<String> {
        self.verify()?;
        let main =
            Slot::open(self.state, DATABASE, self.directory_id.0).map_err(|_| UNAVAILABLE)?;
        if sqlite_main_identity(db).map_err(|_| UNAVAILABLE)? != main.identity {
            return Err(UNAVAILABLE);
        }
        self.verify()?;
        PinnedWindowsDirectory::check_owned_file(&main.file).map_err(|_| UNAVAILABLE)?;
        if identity(main.file.as_raw_handle(), false).map_err(|_| UNAVAILABLE)? != main.identity
            || Slot::open(self.state, DATABASE, self.directory_id.0)
                .map_err(|_| UNAVAILABLE)?
                .identity
                != main.identity
            || sqlite_main_identity(db).map_err(|_| UNAVAILABLE)? != main.identity
        {
            return Err(UNAVAILABLE);
        }
        Ok(epoch_file_identity(&main.identity))
    }
}

fn epoch_file_identity(id: &Identity) -> String {
    // FileIdInfo is a volume u64 and 16 opaque identifier bytes. Canonical
    // big-endian unsigned decimal preserves every byte in the existing
    // "device:inode" string envelope, without JS numeric conversions.
    format!("{}:{}", id.0, u128::from_be_bytes(id.1))
}

/// Participate only in an already-created zero-data slot; no access to
/// the Work database or publication. Hold for the full producer lifetime.
pub fn with_existing_producer<T>(
    state: &Path,
    visit: impl FnOnce(&WorkWriterLifetime<'_>) -> Result<T>,
) -> Result<T> {
    with_existing(state, Mode::Producer, visit)
}

/// Exclude *participating* producers of an already-existing slot. Other
/// writer-generation admission and clean-close evidence remain mandatory.
pub fn with_existing_exclusion<T>(
    state: &Path,
    visit: impl FnOnce(&WorkWriterLifetime<'_>) -> Result<T>,
) -> Result<T> {
    with_existing(state, Mode::Exclusion, visit)
}

fn with_existing<T>(
    state: &Path,
    mode: Mode,
    visit: impl FnOnce(&WorkWriterLifetime<'_>) -> Result<T>,
) -> Result<T> {
    PinnedWindowsDirectory::with_owned_profile(state, |physical, directory| {
        let effect = || {
            let directory_id =
                identity(directory.as_raw_handle(), true).map_err(|_| UNAVAILABLE)?;
            let slot = checked_slot(physical, directory_id.0)?;
            let lock = SlotLock::acquire(&physical.join(SLOT), &slot.identity, mode)?;
            let held = WorkWriterLifetime {
                lock,
                slot,
                directory,
                state: physical,
                directory_id,
                mode,
            };
            held.verify()?;
            let result = visit(&held);
            held.verify()?;
            result
        };
        Ok(effect())
    })
    .map_err(|_| UNAVAILABLE)?
}

/// A still-held, inactive Work stage. It conveys no writer permission and
/// exposes neither the underlying files nor the staged generation. The
/// original exclusive slot lease remains borrowed for the entire visit.
pub struct WindowsPreparedWorkStage<'stage> {
    held: &'stage WorkWriterLifetime<'stage>,
    directory: &'stage File,
    lifetime: &'stage File,
    stage: &'stage File,
    stage_id: Identity,
}

impl WindowsPreparedWorkStage<'_> {
    /// Recheck the original identities, exact namespace and live exclusion.
    pub fn verify(&self) -> Result<()> {
        if !matches!(self.held.mode, Mode::Exclusion) {
            return Err(UNAVAILABLE);
        }
        for file in [self.directory, self.lifetime, self.stage] {
            PinnedWindowsDirectory::check_owned_file(file).map_err(|_| UNAVAILABLE)?;
        }
        let root_id = &self.held.directory_id;
        if &identity(self.directory.as_raw_handle(), true).map_err(|_| UNAVAILABLE)? != root_id
            || identity(self.lifetime.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?
                != self.held.slot.identity
            || identity(self.stage.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?
                != self.stage_id
            || Slot::open(self.held.state, fresh_schema::STAGE, root_id.0)
                .map_err(|_| UNAVAILABLE)?
                .identity
                != self.stage_id
        {
            return Err(UNAVAILABLE);
        }
        fresh_schema::exact_stage_names(self.held.state)?;
        self.held.verify()
    }
}

/// Initialize the exact unpublished files created by the Windows first-run
/// owner. A pathname alone never admits this operation. After both SQLite
/// main connections close, visit only under the same original exclusion.
/// The opaque witness cannot escape the visit. No config, readiness,
/// membership or final path is published.
pub fn with_prepared_fresh_work_stage<T>(
    state: &Path,
    directory: &File,
    lifetime: &File,
    stage: &File,
    visit: impl for<'hold> FnOnce(&'hold WindowsPreparedWorkStage<'hold>) -> T,
) -> Result<T> {
    for file in [directory, lifetime, stage] {
        PinnedWindowsDirectory::check_owned_file(file).map_err(|_| UNAVAILABLE)?;
    }
    let root_id = identity(directory.as_raw_handle(), true).map_err(|_| UNAVAILABLE)?;
    let lifetime_id = identity(lifetime.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?;
    let stage_id = identity(stage.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?;
    if lifetime_id.0 != root_id.0 || stage_id.0 != root_id.0 || lifetime_id == stage_id {
        return Err(UNAVAILABLE);
    }
    with_existing_exclusion(state, |held| {
        if held.directory_id != root_id || held.slot.identity != lifetime_id {
            return Err(UNAVAILABLE);
        }
        fresh_schema::exact_stage_names(held.state)?;
        let named =
            Slot::open(held.state, fresh_schema::STAGE, root_id.0).map_err(|_| UNAVAILABLE)?;
        if named.identity != stage_id || named.file.metadata().map_err(|_| UNAVAILABLE)?.len() != 0
        {
            return Err(UNAVAILABLE);
        }
        let path = held.state.join(fresh_schema::STAGE);
        let mut db = Connection::open_with_flags_and_vfs(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            "win32-longpath",
        )
        .map_err(sql_error)?;
        if sqlite_main_identity(&db).map_err(|_| UNAVAILABLE)? != stage_id {
            return Err(UNAVAILABLE);
        }
        let sealed = held.initialize_fresh_stage_schema(&mut db)?;
        if sqlite_main_identity(&db).map_err(|_| UNAVAILABLE)? != stage_id {
            return Err(UNAVAILABLE);
        }
        db.close().map_err(|(_, error)| sql_error(error))?;
        held.verify()?;
        fresh_schema::exact_stage_names(held.state)?;
        let reopened = Connection::open_with_flags_and_vfs(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            "win32-longpath",
        )
        .map_err(sql_error)?;
        fresh_schema::configure_connection(&reopened)?;
        held.verify_fresh_stage_reopen(&reopened, &sealed)?;
        reopened.close().map_err(|(_, error)| sql_error(error))?;
        let prepared = WindowsPreparedWorkStage {
            held,
            directory,
            lifetime,
            stage,
            stage_id,
        };
        prepared.verify()?;
        // A visitor may return its own error as T. Always recheck the
        // still-held proof before returning that value from the exclusion.
        let result = visit(&prepared);
        prepared.verify()?;
        Ok(result)
    })
}

#[path = "windows/fresh_schema.rs"]
mod fresh_schema;

#[cfg(test)]
#[path = "windows/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "windows/publication_preflight.rs"]
mod publication_preflight;
