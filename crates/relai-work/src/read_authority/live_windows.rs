//! Bounded reader of the *existing* ordinary Windows writer's live WAL.
//! This does not adopt, initialize, repair or open sealed copies of history.
//! A local owner must select the live state and independently establish that
//! the same writer generation owns the Work turn; a path supplies no authority.
use super::{ActiveWorkOwner, ActiveWorkPolicy, ReadWorkError, admit_active_work, verify_work_row};
use relai_config_domain::PinnedWindowsDirectory;
use rusqlite::{Connection, OpenFlags, config::DbConfig, ffi, params};
use std::{
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        fs::{FileExt, OpenOptionsExt},
        io::{AsRawHandle, RawHandle},
    },
    path::Path,
    ptr::null_mut,
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TYPE_DISK, FileIdInfo, FileStandardInfo,
    GetFileInformationByHandleEx, GetFileType, READ_CONTROL,
};

type Result<T> = std::result::Result<T, ReadWorkError>;
const UNAVAILABLE: ReadWorkError = ReadWorkError::HistoryUnavailable;
const SLOTS: [&str; 3] = [
    "durable-state.sqlite",
    "durable-state.sqlite-wal",
    "durable-state.sqlite-shm",
];

#[derive(PartialEq, Eq)]
pub(crate) struct Identity(pub(crate) u64, pub(crate) [u8; 16]);

fn information<T: Default>(file: RawHandle, class: FILE_INFO_BY_HANDLE_CLASS) -> Result<T> {
    let mut data = T::default();
    // SAFETY: the owner keeps the handle alive, and callers select the exact POD
    // output type for the specified Win32 information class.
    if unsafe {
        GetFileInformationByHandleEx(
            file,
            class,
            (&mut data as *mut T).cast(),
            size_of::<T>() as u32,
        )
    } == 0
    {
        return Err(UNAVAILABLE);
    }
    Ok(data)
}

pub(crate) fn identity(handle: RawHandle, directory: bool) -> Result<Identity> {
    // SAFETY: this call only queries the live handle.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(UNAVAILABLE);
    }
    let basic: windows_sys::Win32::Storage::FileSystem::FILE_BASIC_INFO = information(
        handle,
        windows_sys::Win32::Storage::FileSystem::FileBasicInfo,
    )?;
    let info: FILE_STANDARD_INFO = information(handle, FileStandardInfo)?;
    if basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || info.Directory != directory
        || info.DeletePending
        || (!directory && info.NumberOfLinks != 1)
    {
        return Err(UNAVAILABLE);
    }
    let id: FILE_ID_INFO = information(handle, FileIdInfo)?;
    Ok(Identity(id.VolumeSerialNumber, id.FileId.Identifier))
}

pub(crate) struct Slot {
    pub(crate) file: File,
    pub(crate) identity: Identity,
}

impl Slot {
    pub(crate) fn open(state: &Path, name: &str, volume: u64) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            // Read-data access makes this handle participate in share
            // protection; metadata access alone does not.
            .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL)
            // The ordinary SQLite VFS shares READ|WRITE. Do not add DELETE:
            // while these handles live no pre-existing DB, WAL or SHM name
            // can be removed or replaced. An existing writer can still write
            // its own data. This open itself never creates or reads file data.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(state.join(name))
            .map_err(|_| UNAVAILABLE)?;
        PinnedWindowsDirectory::check_owned_file(&file).map_err(|_| UNAVAILABLE)?;
        let identity = identity(file.as_raw_handle(), false)?;
        if identity.0 != volume {
            return Err(UNAVAILABLE);
        }
        Ok(Self { file, identity })
    }
}

pub(crate) fn sqlite_win32_file_uri(path: &Path) -> Result<String> {
    let path = path.to_str().ok_or(UNAVAILABLE)?;
    if !path.starts_with(r"\\?\Volume{") || path.bytes().any(|byte| byte < 0x20) {
        return Err(UNAVAILABLE);
    }
    // SQLite's URI parser unescapes the extended-path '?' before passing the
    // fixed physical filename to its Win32 VFS. Caller-selected fixed URI
    // parameters are appended by the observer; a literal '%' or '#' in an owned directory is data.
    let path = path
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    Ok(format!("file:{path}"))
}

pub(crate) fn sqlite_main_identity(db: &Connection) -> Result<Identity> {
    let mut main: RawHandle = null_mut();
    // SAFETY: SQLite owns the connection and handle. This Win32 VFS
    // control only writes the immediate HANDLE-sized output.
    let status = unsafe {
        ffi::sqlite3_file_control(
            db.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_WIN32_GET_HANDLE,
            (&mut main as *mut RawHandle).cast(),
        )
    };
    if status != ffi::SQLITE_OK || main.is_null() {
        return Err(UNAVAILABLE);
    }
    identity(main, false)
}

/// A scoped Work observer, never a connection to share with a writer.
pub struct WindowsLiveWorkHistory<'scope> {
    // Drop the SQLite connection before dropping the pins for all three slots.
    db: Connection,
    state: &'scope Path,
    directory: &'scope File,
    directory_id: Identity,
    slots: [Slot; 3],
    writer_current: &'scope dyn Fn() -> bool,
}

/// The existing app owner selects the active profile's state directory and
/// supplies the exact writer-generation check for its live turn. It cannot be
/// a caller field, a configured path check or a mere process-exists assertion.
/// Keeping SQLite read-only does not replace the sole writer's first-bind or
/// taskProgress compare-and-commit step.
pub fn with_windows_live_work_history<T>(
    state: &Path,
    writer_current: &dyn Fn() -> bool,
    visit: impl FnOnce(&mut WindowsLiveWorkHistory<'_>) -> Result<T>,
) -> Result<T> {
    if !writer_current() {
        return Err(UNAVAILABLE);
    }
    PinnedWindowsDirectory::with_owned_profile(state, |physical, directory| {
        let observed = || {
            let mut held = WindowsLiveWorkHistory::open(physical, directory, writer_current)?;
            let result = visit(&mut held);
            held.verify()?;
            result
        };
        Ok(observed())
    })
    .map_err(|_: io::Error| UNAVAILABLE)?
}

/// Comparison inputs borrowed from an already authenticated and admitted
/// current owner turn, not a new lease or deserializable issue authority.
/// The ordinary writer remains the sole source of the exact non-null receipt.
/// `workspace = None` means an already-authorized projectless operation,
/// never auto-selection or permission to bind Work.
pub struct WindowsLeasedWorkRead<'turn> {
    pub work_id: &'turn str,
    pub principal: &'turn str,
    pub workspace: Option<&'turn str>,
    pub request_id: &'turn str,
    pub exact_custody: &'turn str,
    pub clear_revision: u64,
}

impl WindowsLeasedWorkRead<'_> {
    fn admit(&self, db: &mut Connection) -> Result<ActiveWorkOwner> {
        const MAX_CUSTODY: usize = 2048;
        let token = self.request_id.as_bytes();
        if token.len() != 36
            || token[14] != b'4'
            || !matches!(token[19], b'8' | b'9' | b'a' | b'b')
            || !token.iter().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => *b == b'-',
                _ => b.is_ascii_digit() || matches!(b, b'a'..=b'f'),
            })
            || !(1..=MAX_CUSTODY).contains(&self.exact_custody.len())
        {
            return Err(UNAVAILABLE);
        }
        let policy = match self.workspace {
            Some(alias) => ActiveWorkPolicy::Bound {
                selected_workspace: Some(alias),
            },
            None => ActiveWorkPolicy::Unbound,
        };
        let mut matches = Ok(false);
        let work = verify_work_row(
            db,
            self.work_id,
            self.principal,
            policy,
            false,
            |snapshot, work| {
                if work.clear_revision == self.clear_revision {
                    // Co-observe this claim in the same SQLite snapshot as the
                    // settled Work. Compare opaque bytes, do not parse, mint or
                    // recover a platform-specific process custody receipt.
                    matches = snapshot.query_row(
                        "SELECT EXISTS(SELECT 1 FROM main.work_read_handoff_leases_v1
                       WHERE work_id=?1 AND token=?2 AND typeof(custody)='text'
                         AND length(CAST(custody AS BLOB)) BETWEEN 1 AND ?4
                         AND CAST(custody AS BLOB)=?3
                         AND EXISTS(SELECT 1 FROM main.sqlite_schema
                           WHERE name='work_read_handoff_leases_v1' AND type='table'))",
                        params![
                            self.work_id,
                            self.request_id,
                            self.exact_custody.as_bytes(),
                            MAX_CUSTODY
                        ],
                        |row| row.get::<_, bool>(0),
                    );
                }
            },
        )?;
        matches?.then_some(ActiveWorkOwner(work)).ok_or(UNAVAILABLE)
    }
}

/// Observe an already-admitted, still-leased Work through its synchronous
/// read-only scope. A changed claim, Work or turn discards the result before
/// disclosure. The writer and admitted request must independently remain
/// current; a PID, path, echo or matching SQLite row is not that assurance.
/// The caller remains responsible for stopping and draining any effect, then
/// releasing its own lease. This function never begins a write, spawns a
/// reader, creates a claim, or proves that any process has drained.
pub fn with_windows_leased_work_read<T>(
    state: &Path,
    writer_and_turn_current: &dyn Fn() -> bool,
    claim: WindowsLeasedWorkRead<'_>,
    observe: impl FnOnce(&ActiveWorkOwner) -> Result<T>,
) -> Result<T> {
    let revoked = std::cell::Cell::new(false);
    let current = || {
        if !revoked.get() && writer_and_turn_current() {
            true
        } else {
            revoked.set(true);
            false
        }
    };
    with_windows_live_work_history(state, &current, |held| {
        held.verify()?;
        let before = claim.admit(&mut held.db)?;
        held.verify()?;
        let result = observe(&before);
        held.verify()?;
        let after = claim.admit(&mut held.db)?;
        if before.updated_at_ms() != after.updated_at_ms()
            || before.payload_sha256() != after.payload_sha256()
        {
            return Err(UNAVAILABLE);
        }
        result
    })
}

impl<'scope> WindowsLiveWorkHistory<'scope> {
    fn open(
        state: &'scope Path,
        directory: &'scope File,
        writer_current: &'scope dyn Fn() -> bool,
    ) -> Result<Self> {
        let directory_id = identity(directory.as_raw_handle(), true)?;
        let slots = [
            Slot::open(state, SLOTS[0], directory_id.0)?,
            Slot::open(state, SLOTS[1], directory_id.0)?,
            Slot::open(state, SLOTS[2], directory_id.0)?,
        ];
        if !writer_current() {
            return Err(UNAVAILABLE);
        }
        // Refuse closed non-WAL databases before SQLite can consult rollback
        // journal names. Only the fixed, attested main slot supplies this header.
        let mut header = [0; 20];
        if slots[0]
            .file
            .seek_read(&mut header, 0)
            .map_err(|_| UNAVAILABLE)?
            != header.len()
            || &header[..16] != b"SQLite format 3\0"
            || header[18..] != [2, 2]
        {
            return Err(UNAVAILABLE);
        }
        // The Win32 VFS would use OPEN_ALWAYS for WAL/SHM. All three fixed
        // slots *already exist* and are pinned through close; it cannot create
        // replacements. Unlike in the stock Unix VFS, HAS_MOVED is unsupported;
        // obtain and check the actual SQLite main handle before doing SQL.
        let db = Connection::open_with_flags_and_vfs(
            format!(
                "{}?mode=ro&readonly_shm=1",
                sqlite_win32_file_uri(&state.join(SLOTS[0]))?
            ),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_URI,
            "win32-longpath",
        )?;
        let held = Self {
            db,
            state,
            directory,
            directory_id,
            slots,
            writer_current,
        };
        held.verify()?;
        if !held.db.is_readonly("main")? {
            return Err(UNAVAILABLE);
        }
        held.db
            .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        held.db.busy_timeout(Duration::from_millis(350))?;
        held.db.pragma_update(None, "trusted_schema", false)?;
        held.db.pragma_update(None, "query_only", true)?;
        held.db.pragma_update(None, "temp_store", "MEMORY")?;
        if held
            .db
            .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))?
            != "wal"
        {
            return Err(UNAVAILABLE);
        }
        held.verify()?;
        Ok(held)
    }

    fn verify(&self) -> Result<()> {
        if !(self.writer_current)()
            || identity(self.directory.as_raw_handle(), true)? != self.directory_id
        {
            return Err(UNAVAILABLE);
        }
        PinnedWindowsDirectory::check_owned_file(self.directory).map_err(|_| UNAVAILABLE)?;
        for (name, slot) in SLOTS.into_iter().zip(&self.slots) {
            PinnedWindowsDirectory::check_owned_file(&slot.file).map_err(|_| UNAVAILABLE)?;
            if identity(slot.file.as_raw_handle(), false)? != slot.identity
                || Slot::open(self.state, name, self.directory_id.0)?.identity != slot.identity
            {
                return Err(UNAVAILABLE);
            }
        }
        if sqlite_main_identity(&self.db)? != self.slots[0].identity {
            return Err(UNAVAILABLE);
        }
        (self.writer_current)().then_some(()).ok_or(UNAVAILABLE)
    }

    pub fn admit_active(
        &mut self,
        work_id: &str,
        principal: &str,
        policy: ActiveWorkPolicy<'_>,
    ) -> Result<ActiveWorkOwner> {
        self.verify()?;
        let result = admit_active_work(&mut self.db, work_id, principal, policy);
        self.verify()?;
        result
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::read_authority::tests::{WORK, seed_schema, write};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::{cell::Cell, fs, path::PathBuf};

    pub(crate) fn fixture() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        // A literal directory with URI punctuation must not change the VFS
        // query string. NTFS excludes '?', but allows '#' and '%'.
        let state = temp.path().canonicalize().unwrap().join("fixture#%20");
        fs::create_dir(&state).unwrap();
        (temp, state)
    }

    fn contents(state: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
        let mut rows: Vec<_> = fs::read_dir(state)
            .unwrap()
            .map(|row| {
                let row = row.unwrap();
                (row.file_name(), fs::read(row.path()).unwrap())
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    pub(crate) fn posix_replace(state: &Path, source: &str, destination: &str) -> bool {
        use std::{mem::offset_of, os::windows::ffi::OsStrExt};
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_RENAME_INFO, FileRenameInfoEx, SetFileInformationByHandle,
        };
        let source = OpenOptions::new()
            .read(true)
            .access_mode(DELETE | FILE_READ_DATA)
            .open(state.join(source))
            .unwrap();
        #[repr(C)]
        struct Rename {
            flags: u32,
            root: RawHandle,
            filename_bytes: u32,
            filename: [u16; 4096],
        }
        assert_eq!(
            offset_of!(Rename, filename),
            offset_of!(FILE_RENAME_INFO, FileName)
        );
        let destination = state.join(destination);
        let destination: Vec<_> = destination.as_os_str().encode_wide().collect();
        let mut request = Rename {
            // FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS.
            flags: 3,
            root: null_mut(),
            filename_bytes: (destination.len() * 2) as u32,
            filename: [0; 4096],
        };
        request.filename[..destination.len()].copy_from_slice(&destination);
        // SAFETY: both source and populated request are valid through the
        // call; both paths refer to disposable test-owned fixtures.
        unsafe {
            SetFileInformationByHandle(
                source.as_raw_handle(),
                FileRenameInfoEx,
                (&request as *const Rename).cast(),
                size_of::<Rename>() as u32,
            ) != 0
        }
    }

    #[test]
    fn pinned_names_refuse_even_posix_replacement_before_sqlite_open() {
        let (_fixture, state) = fixture();
        fs::write(state.join("ordinary"), b"replacement").unwrap();
        fs::write(state.join("other"), b"original").unwrap();
        // A successful control in this exact NTFS fixture distinguishes a
        // real sharing refusal from no FileRenameInfoEx support.
        assert!(posix_replace(&state, "ordinary", "other"));
        assert_eq!(fs::read(state.join("other")).unwrap(), b"replacement");
        for name in SLOTS {
            fs::write(state.join(name), b"original").unwrap();
            fs::write(state.join("next"), b"replacement").unwrap();
            let before = contents(&state);
            PinnedWindowsDirectory::with_owned_profile(&state, |physical, directory| {
                let volume = identity(directory.as_raw_handle(), true)
                    .map_err(|_| io::Error::other("invalid fixture owner"))?
                    .0;
                let held = Slot::open(physical, name, volume)
                    .map_err(|_| io::Error::other("invalid fixture slot"))?;
                assert!(
                    !posix_replace(&state, "next", name),
                    "open slot was replaced: {name}"
                );
                assert_eq!(contents(&state), before);
                assert!(
                    identity(held.file.as_raw_handle(), false)
                        .ok()
                        .is_some_and(|id| id == held.identity)
                );
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn observes_live_settlement_but_never_binds_even_with_current_writer() {
        let (_fixture, state) = fixture();
        let mut writer = Connection::open(state.join(SLOTS[0])).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        seed_schema(&writer);
        let same = URL_SAFE_NO_PAD.encode([1; 32]);
        let foreign = URL_SAFE_NO_PAD.encode([2; 32]);
        write(&mut writer, 10, &same, "running", "", true);
        let current = Cell::new(true);
        let before = contents(&state);
        assert_eq!(before.len(), 3);
        with_windows_live_work_history(&state, &|| current.get(), |held| {
            let policy = ActiveWorkPolicy::FirstBind {
                selected_workspace: "fixture",
            };
            let proposed = held.admit_active(WORK, &same, policy)?;
            assert_eq!(proposed.previous_workspace(), None);
            assert_eq!(proposed.workspace(), "fixture");
            assert_eq!(proposed.updated_at_ms(), 10);
            assert_eq!(
                held.admit_active(WORK, &foreign, policy).err(),
                Some(ReadWorkError::UnknownWork)
            );
            assert_eq!(
                held.admit_active(
                    WORK,
                    &same,
                    ActiveWorkPolicy::Bound {
                        selected_workspace: Some("fixture")
                    }
                )
                .err(),
                Some(ReadWorkError::WorkspaceBindingRequired)
            );
            for name in SLOTS {
                // An ordinary rename cannot remove any of the actual handles
                // under SQLite, even though the writer can still commit.
                assert!(fs::rename(state.join(name), state.join("moved")).is_err());
            }
            assert!(fs::rename(&state, state.with_extension("moved")).is_err());
            Ok(())
        })
        .unwrap();
        assert_eq!(contents(&state), before);
        assert_eq!(
            with_windows_live_work_history(&state, &|| current.get(), |_| {
                current.set(false);
                Ok(())
            }),
            Err(UNAVAILABLE),
        );
        assert_eq!(contents(&state), before);
        current.set(true);
        // Only the writer settles the first-bind; one later transaction sees it.
        write(&mut writer, 11, &same, "running", "fixture", true);
        with_windows_live_work_history(&state, &|| current.get(), |held| {
            let bound = held.admit_active(
                WORK,
                &same,
                ActiveWorkPolicy::Bound {
                    selected_workspace: Some("fixture"),
                },
            )?;
            assert_eq!(bound.previous_workspace(), Some("fixture"));
            assert_eq!(bound.updated_at_ms(), 11);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn exact_read_claim_and_non_cancelled_authority_survive_until_disclosure() {
        let (_fixture, state) = fixture();
        let mut writer = Connection::open(state.join(SLOTS[0])).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
             CREATE TABLE work_read_handoff_leases_v1(
                 work_id TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE, custody TEXT
             ) STRICT;",
            )
            .unwrap();
        seed_schema(&writer);
        let principal = URL_SAFE_NO_PAD.encode([1; 32]);
        write(&mut writer, 10, &principal, "running", "fixture", true);

        const TURN: &str = "01234567-89ab-4def-8abc-0123456789ab";
        const REPLACEMENT: &str = "01234567-89ab-4def-8abc-0123456789ac";
        // Test row only. No Windows process custody format or writer is minted.
        const CUSTODY: &str = "{\"fixture\":\"existing owner receipt\"}";
        let claim = || WindowsLeasedWorkRead {
            work_id: WORK,
            principal: &principal,
            workspace: Some("fixture"),
            request_id: TURN,
            exact_custody: CUSTODY,
            clear_revision: 0,
        };
        let set = |writer: &Connection, token: &str, custody: Option<&str>| {
            writer
                .execute(
                    "INSERT INTO work_read_handoff_leases_v1 VALUES(?1,?2,?3)
                 ON CONFLICT(work_id) DO UPDATE SET token=excluded.token,custody=excluded.custody",
                    params![WORK, token, custody],
                )
                .unwrap();
        };
        let refuses = || -> Result<()> { panic!("unadmitted fixture read") };
        assert_eq!(
            with_windows_leased_work_read(&state, &|| true, claim(), |_| refuses()),
            Err(UNAVAILABLE)
        );
        for (token, record) in [
            (TURN, None),
            (REPLACEMENT, Some(CUSTODY)),
            (TURN, Some("decoy")),
        ] {
            set(&writer, token, record);
            let before = contents(&state);
            assert_eq!(
                with_windows_leased_work_read(&state, &|| true, claim(), |_| refuses()),
                Err(UNAVAILABLE)
            );
            assert_eq!(contents(&state), before);
        }
        set(&writer, TURN, Some(CUSTODY));
        let before = contents(&state);
        assert_eq!(
            with_windows_leased_work_read(&state, &|| true, claim(), |owner| {
                assert_eq!(owner.workspace(), "fixture");
                assert_eq!(owner.clear_revision(), 0);
                Ok("bounded fixture result")
            }),
            Ok("bounded fixture result")
        );
        assert_eq!(
            with_windows_leased_work_read(
                &state,
                &|| true,
                WindowsLeasedWorkRead {
                    clear_revision: 1,
                    ..claim()
                },
                |_| refuses(),
            ),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            with_windows_leased_work_read(
                &state,
                &|| true,
                WindowsLeasedWorkRead {
                    workspace: None,
                    ..claim()
                },
                |_| refuses(),
            ),
            Err(ReadWorkError::WorkspaceMismatch)
        );
        assert_eq!(
            with_windows_leased_work_read(&state, &|| false, claim(), |_| refuses()),
            Err(UNAVAILABLE)
        );
        let live = Cell::new(true);
        assert_eq!(
            with_windows_leased_work_read(&state, &|| live.get(), claim(), |_| {
                live.set(false);
                Ok("cancelled: not disclosed")
            }),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            contents(&state),
            before,
            "cancellation never releases the writer's claim"
        );
        assert_eq!(
            with_windows_leased_work_read(&state, &|| true, claim(), |_| {
                set(&writer, REPLACEMENT, Some(CUSTODY));
                Ok("replaced: not disclosed")
            }),
            Err(UNAVAILABLE)
        );
        let durable: String = writer
            .query_row(
                "SELECT token FROM work_read_handoff_leases_v1 WHERE work_id=?1",
                [WORK],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(durable, REPLACEMENT, "observer cannot release any claim");
        set(&writer, TURN, Some(CUSTODY));
        assert_eq!(
            with_windows_leased_work_read(&state, &|| true, claim(), |_| {
                // An inert input changes the Work seal despite an otherwise
                // matching fixture claim. The prior observation is stale.
                write(&mut writer, 11, &principal, "running", "fixture", true);
                Ok("updated Work: not disclosed")
            }),
            Err(UNAVAILABLE)
        );
        write(&mut writer, 12, &principal, "running", "", true);
        set(&writer, TURN, Some(CUSTODY));
        assert_eq!(
            with_windows_leased_work_read(&state, &|| true, claim(), |_| refuses()),
            Err(ReadWorkError::WorkspaceBindingRequired)
        );
        assert_eq!(
            with_windows_leased_work_read(
                &state,
                &|| true,
                WindowsLeasedWorkRead {
                    workspace: None,
                    ..claim()
                },
                |owner| Ok(owner.workspace().is_empty()),
            ),
            Ok(true),
            "an already authorized projectless read does not bind Work"
        );
    }

    #[test]
    fn refuses_missing_linked_and_nonwal_history_without_opening_an_effect() {
        for replaced in SLOTS {
            let (_fixture, state) = fixture();
            for name in SLOTS.into_iter().filter(|name| *name != replaced) {
                fs::write(state.join(name), b"sentinel").unwrap();
            }
            let before = contents(&state);
            assert_eq!(
                with_windows_live_work_history(&state, &|| true, |_| -> Result<()> {
                    panic!("unowned call")
                }),
                Err(UNAVAILABLE)
            );
            assert_eq!(contents(&state), before);
            fs::write(state.join("external"), b"untouched").unwrap();
            fs::hard_link(state.join("external"), state.join(replaced)).unwrap();
            let before = contents(&state);
            assert_eq!(
                with_windows_live_work_history(&state, &|| true, |_| -> Result<()> {
                    panic!("hardlink")
                }),
                Err(UNAVAILABLE)
            );
            assert_eq!(contents(&state), before);
        }
        let (_fixture, state) = fixture();
        let db = Connection::open(state.join(SLOTS[0])).unwrap();
        seed_schema(&db);
        fs::write(state.join(SLOTS[1]), b"not wal").unwrap();
        fs::write(state.join(SLOTS[2]), b"not shm").unwrap();
        let before = contents(&state);
        assert_eq!(
            with_windows_live_work_history(&state, &|| true, |_| -> Result<()> {
                panic!("non-WAL")
            }),
            Err(UNAVAILABLE)
        );
        assert_eq!(contents(&state), before);
    }

    #[test]
    fn refuses_reparse_state_or_any_slot_and_unsafe_slot_acl() {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        for replaced in SLOTS {
            let (_fixture, state) = fixture();
            let outside = state.with_extension("outside");
            fs::write(&outside, b"untouched").unwrap();
            for name in SLOTS.into_iter().filter(|name| *name != replaced) {
                fs::write(state.join(name), b"sentinel").unwrap();
            }
            let slot = state.join(replaced);
            symlink_file(&outside, &slot).unwrap();
            // NTFS read_link may report a drive path without the verbatim
            // prefix used by canonicalize. Compare resolved paths once and
            // keep the actual link target returned by Windows for rechecking.
            let target = fs::read_link(&slot).unwrap();
            assert!(target.is_absolute());
            assert_eq!(
                target.canonicalize().unwrap(),
                outside.canonicalize().unwrap()
            );
            let before = contents(&state);
            assert_eq!(
                with_windows_live_work_history(&state, &|| true, |_| -> Result<()> {
                    panic!("reparse")
                }),
                Err(UNAVAILABLE)
            );
            assert_eq!(fs::read_link(&slot).unwrap(), target);
            assert_eq!(contents(&state), before);
            assert_eq!(fs::read(&outside).unwrap(), b"untouched");
        }
        let (_fixture, state) = fixture();
        let outside = state.with_extension("link");
        symlink_dir(&state, &outside).unwrap();
        let before = contents(&state);
        assert_eq!(
            with_windows_live_work_history(&outside, &|| true, |_| -> Result<()> {
                panic!("linked directory")
            }),
            Err(UNAVAILABLE)
        );
        assert_eq!(contents(&state), before);

        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let mut writer = Connection::open(state.join(SLOTS[0])).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        seed_schema(&writer);
        write(
            &mut writer,
            10,
            &URL_SAFE_NO_PAD.encode([1; 32]),
            "running",
            "fixture",
            true,
        );
        for name in SLOTS {
            let path = state.join(name);
            for arguments in [["/grant", "*S-1-1-0:(W)"], ["/remove:g", "*S-1-1-0"]] {
                // Keep subprocess chatter from splitting another libtest result line.
                assert!(
                    std::process::Command::new(system.join("icacls.exe"))
                        .arg(&path)
                        .args(arguments)
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
                // Test all three independently; restore each disposable ACL
                // before weakening the next.
                if arguments[0] == "/grant" {
                    let before = contents(&state);
                    assert_eq!(
                        with_windows_live_work_history(&state, &|| true, |_| -> Result<()> {
                            panic!("weak slot ACL")
                        }),
                        Err(UNAVAILABLE),
                        "{name}"
                    );
                    assert_eq!(contents(&state), before);
                }
            }
        }
    }
}
