//! Inert NTFS preflight only. No rename, configuration, generation, or
//! writer startup: the product has no proven namespace-durability receipt.
use super::*;
use crate::read_authority::live_windows::tests::fixture;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::FromRawHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, GENERIC_READ, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, ReOpenFile,
    },
};

const BYTE_LIMIT: u64 = 64 * 1024;
const COLLISION: &str = "inert-publication-target.sqlite";

fn exact_inert_namespace(state: &Path) -> bool {
    let Ok(names) = fs::read_dir(state).and_then(|rows| {
        rows.map(|row| row.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()
    }) else {
        return false;
    };
    names.len() == 2
        && names.iter().any(|name| name == SLOT)
        && names.iter().any(|name| name == DATABASE)
}

fn digest(mut file: &File) -> io::Result<[u8; 32]> {
    let len = file.metadata()?.len();
    if !(1..=BYTE_LIMIT).contains(&len) {
        return Err(io::Error::other("unexpected inert fixture size"));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(BYTE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len || file.metadata()?.len() != len {
        return Err(io::Error::other("inert fixture size changed"));
    }
    Ok(Sha256::digest(bytes).into())
}

fn reopen_delete_no_write(witness: &File) -> io::Result<File> {
    // The retained witness came from CreateFile via OpenOptions, shares
    // DELETE, and never had write access. ReOpenFile binds the exact object,
    // not a pathname; the returned DELETE handle does not share writes.
    let raw = unsafe {
        ReOpenFile(
            witness.as_raw_handle(),
            GENERIC_READ | DELETE,
            FILE_SHARE_READ,
            0,
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ReOpenFile returned a newly owned live HANDLE.
    Ok(unsafe { File::from_raw_handle(raw) })
}

fn matching_closed_object(
    state: &Path,
    file: &File,
    expected_id: &Identity,
    expected_digest: &[u8; 32],
) -> bool {
    exact_inert_namespace(state)
        && PinnedWindowsDirectory::check_owned_file(file).is_ok()
        && identity(file.as_raw_handle(), false).as_ref() == Ok(expected_id)
        && digest(file)
            .as_ref()
            .is_ok_and(|observed| observed == expected_digest)
}

#[test]
fn same_object_delete_preflight_needs_a_closed_vfs_and_never_publishes() {
    let (_temp, state) = fixture();
    fs::write(state.join(SLOT), []).unwrap();
    with_existing_exclusion(&state, |held| {
        let path = held.state.join(DATABASE);
        let vfs_open = |access| {
            Connection::open_with_flags_and_vfs(
                &path,
                access | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                "win32-longpath",
            )
        };
        let stage =
            vfs_open(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE).unwrap();
        stage
            .execute_batch(
                "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
             BEGIN IMMEDIATE; CREATE TABLE inert(value INTEGER NOT NULL);
             INSERT INTO inert VALUES(7); COMMIT;",
            )
            .unwrap();
        let finalized_stage_id = sqlite_main_identity(&stage).unwrap();
        let finalized_stage_fields = held.verified_database_identity(&stage)?;
        stage.close().unwrap();

        // Finalization happens before the sealing witness. The digest is
        // not sampled while writable SQLite is still holding the object.
        let write_probe = || {
            OpenOptions::new()
                .write(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(&path)
        };
        drop(write_probe().unwrap()); // ACL/control positive; writes no data.
        let witness = OpenOptions::new()
            .read(true)
            .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .unwrap();
        // Install the independent witness first so unwinding also closes
        // either read VFS handle before the witness and then the guard.
        let read = vfs_open(OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let original_vfs = sqlite_main_identity(&read).unwrap();
        let generation_fields = held.verified_database_identity(&read)?;
        assert!(finalized_stage_id == original_vfs);
        assert_eq!(finalized_stage_fields, generation_fields);
        assert!(PinnedWindowsDirectory::check_owned_file(&witness).is_ok());
        assert!(identity(witness.as_raw_handle(), false).unwrap() == original_vfs);
        assert_eq!(
            write_probe().unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        let expected_digest = digest(&witness).unwrap();
        assert_eq!(
            reopen_delete_no_write(&witness).unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32),
        );
        read.close().unwrap();

        let candidate = reopen_delete_no_write(&witness).unwrap();
        assert!(matching_closed_object(
            held.state,
            &candidate,
            &original_vfs,
            &expected_digest
        ));
        assert_eq!(
            write_probe().unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        let mut wrong_digest = expected_digest;
        wrong_digest[0] ^= 1;
        assert!(!matching_closed_object(
            held.state,
            &candidate,
            &original_vfs,
            &wrong_digest
        ));
        for negative in [
            COLLISION,
            "durable-state.sqlite-wal",
            "durable-state.sqlite-shm",
            "durable-state.sqlite-journal",
            "unrecognized-orphan",
        ] {
            let negative = held.state.join(negative);
            let mut none = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&negative)
                .unwrap();
            std::io::Write::write_all(&mut none, b"inert negative").unwrap();
            drop(none);
            assert!(!matching_closed_object(
                held.state,
                &candidate,
                &original_vfs,
                &expected_digest
            ));
            assert_eq!(fs::read(&negative).unwrap(), b"inert negative");
            fs::remove_file(&negative).unwrap();
        }
        assert!(matching_closed_object(
            held.state,
            &candidate,
            &original_vfs,
            &expected_digest
        ));

        // No namespace durability receipt exists. Do not exercise rename
        // or create a ready/config name; release DELETE before VFS reopens.
        drop(candidate);
        let read_again = vfs_open(OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            held.verified_database_identity(&read_again)?,
            generation_fields
        );
        assert_eq!(digest(&witness).unwrap(), expected_digest);
        assert_eq!(
            read_again
                .query_row("SELECT value FROM inert", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            7
        );
        read_again.close().unwrap();
        assert!(exact_inert_namespace(held.state));
        assert!(!held.state.join(COLLISION).exists());
        held.verify()
    })
    .unwrap();
}
