//! Inert NTFS preflight and synthetic rename only. No configuration,
//! generation, writer startup, readiness, or crash simulation.
use super::*;
use crate::read_authority::live_windows::tests::fixture;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom},
    mem::{offset_of, size_of},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::FromRawHandle},
    ptr::copy_nonoverlapping,
};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_MODE_INFORMATION, FILE_WRITE_THROUGH, FileModeInformation, NtQueryInformationFile,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, GENERIC_READ, INVALID_HANDLE_VALUE, STATUS_SUCCESS},
    Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileRenameInfo, GetVolumeInformationByHandleW, READ_CONTROL, ReOpenFile,
        SetFileInformationByHandle,
    },
    System::IO::IO_STATUS_BLOCK,
};

const BYTE_LIMIT: u64 = 64 * 1024;
const COLLISION: &str = "inert-publication-target.sqlite";

fn exact_namespace_named(state: &Path, sqlite_name: &str) -> bool {
    let Ok(names) = fs::read_dir(state).and_then(|rows| {
        rows.map(|row| row.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()
    }) else {
        return false;
    };
    names.len() == 2
        && names.iter().any(|name| name == SLOT)
        && names.iter().any(|name| name == sqlite_name)
}

fn exact_inert_namespace(state: &Path) -> bool {
    exact_namespace_named(state, DATABASE)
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

fn reopen_delete_no_write(witness: &File, flags: u32) -> io::Result<File> {
    // The retained witness came from CreateFile via OpenOptions, shares
    // DELETE, and never had write access. ReOpenFile binds the exact object,
    // not a pathname; the returned DELETE handle does not share writes.
    let raw = unsafe {
        ReOpenFile(
            witness.as_raw_handle(),
            GENERIC_READ | DELETE,
            FILE_SHARE_READ,
            flags,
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
            reopen_delete_no_write(&witness, 0)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32),
        );
        read.close().unwrap();

        let candidate = reopen_delete_no_write(&witness, 0).unwrap();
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

// Verify the file-system and open-mode bits on this exact held handle, not
// a path, a separate probe handle, or the flags we merely requested.
fn ntfs_write_through(file: &File) -> bool {
    let mut name = [0_u16; 16];
    let mut status = IO_STATUS_BLOCK::default();
    let mut mode = FILE_MODE_INFORMATION::default();
    // SAFETY: the handle remains live and the output buffers match the
    // documented optional Win32 and fixed-size native query arguments.
    unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        ) != 0
            && name[..5] == [b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0]
            && NtQueryInformationFile(
                file.as_raw_handle(),
                &mut status,
                (&mut mode as *mut FILE_MODE_INFORMATION).cast(),
                size_of::<FILE_MODE_INFORMATION>() as u32,
                FileModeInformation,
            ) == STATUS_SUCCESS
            && status.Information == size_of::<FILE_MODE_INFORMATION>()
            && mode.Mode & FILE_WRITE_THROUGH != 0
    }
}

// Match the stock Win32 no-replace buffer, including the fully qualified
// target and null RootDirectory. The held config-domain profile supplies
// the physical Volume-GUID path, and its directory pins remain live.
fn rename_inert_same_directory(held: &WorkWriterLifetime<'_>, candidate: &File) -> io::Result<()> {
    rename_fixture_name(held, candidate, COLLISION)
}

fn rename_fixture_name(
    held: &WorkWriterLifetime<'_>,
    candidate: &File,
    name: &str,
) -> io::Result<()> {
    held.verify().map_err(io::Error::other)?;
    if !matches!(name, COLLISION | DATABASE) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid fixture destination",
        ));
    }
    let target = held.state.join(name);
    let mut name: Vec<u16> = target.as_os_str().encode_wide().collect();
    if !target.is_absolute() || name.is_empty() || name.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid inert target",
        ));
    }
    let name_bytes = name.len() * size_of::<u16>();
    name.push(0);
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset + name_bytes + size_of::<u16>();
    let api_bytes = u32::try_from(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid inert target length"))?;
    let mut storage = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
    let rename = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the aligned allocation contains the complete UTF-16 tail;
    // FileNameLength excludes the terminator. The source handle stays live.
    let ok = unsafe {
        (*rename).Anonymous.ReplaceIfExists = false;
        (*rename).RootDirectory = null_mut();
        (*rename).FileNameLength = name_bytes as u32;
        copy_nonoverlapping(
            name.as_ptr(),
            storage.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            candidate.as_raw_handle(),
            FileRenameInfo,
            storage.as_ptr().cast(),
            api_bytes,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn checked_inert_rename(
    held: &WorkWriterLifetime<'_>,
    candidate: &File,
    expected_id: &Identity,
    expected_digest: &[u8; 32],
) -> io::Result<()> {
    if held.verify().is_err()
        || expected_id.0 != held.directory_id.0
        || !ntfs_write_through(candidate)
        || !matching_closed_object(held.state, candidate, expected_id, expected_digest)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsafe inert stage",
        ));
    }
    rename_inert_same_directory(held, candidate)
}

#[test]
fn finalized_fixture_renames_same_object_no_replace_without_readiness() {
    let (_temp, state) = fixture();
    fs::write(state.join(SLOT), []).unwrap();
    with_existing_exclusion(&state, |held| {
        let source = held.state.join(DATABASE);
        let dest = held.state.join(COLLISION);
        let vfs_open = |path: &Path, flags| {
            Connection::open_with_flags_and_vfs(
                path,
                flags | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                "win32-longpath",
            )
        };
        let writer = vfs_open(
            &source,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .unwrap();
        writer
            .execute_batch(
                "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
             BEGIN IMMEDIATE; CREATE TABLE inert(value INTEGER NOT NULL);
             INSERT INTO inert VALUES(7); COMMIT;",
            )
            .unwrap();
        let original_id = sqlite_main_identity(&writer).unwrap();
        let physical_fields = held.verified_database_identity(&writer)?;
        writer.close().unwrap();

        let write_probe = |path: &Path| {
            OpenOptions::new()
                .write(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(path)
        };
        drop(write_probe(&source).unwrap()); // ACL positive; writes no bytes.
        let witness_for = |path: &Path| {
            OpenOptions::new()
                .read(true)
                .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .unwrap()
        };
        let before = witness_for(&source);
        let vfs = vfs_open(&source, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(held.verified_database_identity(&vfs)?, physical_fields);
        assert!(identity(before.as_raw_handle(), false).unwrap() == original_id);
        assert!(PinnedWindowsDirectory::check_owned_file(&before).is_ok());
        let expected_digest = digest(&before).unwrap();
        assert_eq!(
            write_probe(&source).unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        vfs.close().unwrap();

        let candidate = reopen_delete_no_write(&before, FILE_FLAG_WRITE_THROUGH).unwrap();
        assert!(ntfs_write_through(&candidate));
        assert!(matching_closed_object(
            held.state,
            &candidate,
            &original_id,
            &expected_digest
        ));
        // Transfer the independent read witness to the exact DELETE+read
        // handle. It denies external writes and deletes throughout the move.
        // Close the redundant source open before SetFileInformationByHandle.
        drop(before);
        assert_eq!(
            write_probe(&source).unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );

        let mut wrong_digest = expected_digest;
        wrong_digest[0] ^= 1;
        assert_eq!(
            checked_inert_rename(held, &candidate, &original_id, &wrong_digest)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!dest.exists());
        for name in [
            COLLISION,
            "durable-state.sqlite-wal",
            "durable-state.sqlite-shm",
            "durable-state.sqlite-journal",
            "inert-publication-target.sqlite-wal",
            "unrecognized-orphan",
        ] {
            let extra = held.state.join(name);
            let mut extra_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&extra)
                .unwrap();
            std::io::Write::write_all(&mut extra_file, b"inert negative").unwrap();
            drop(extra_file);
            assert_eq!(
                checked_inert_rename(held, &candidate, &original_id, &expected_digest)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
            if name == COLLISION {
                // Confirm the real same-handle no-replace syscall also
                // refuses the existing name independent of the guard.
                let collision = rename_inert_same_directory(held, &candidate).unwrap_err();
                assert_eq!(
                    collision.kind(),
                    io::ErrorKind::AlreadyExists,
                    "unexpected no-replace collision status: {:?}",
                    collision.raw_os_error()
                );
            }
            assert_eq!(fs::read(&extra).unwrap(), b"inert negative");
            assert!(source.exists());
            assert_eq!(digest(&candidate).unwrap(), expected_digest);
            fs::remove_file(extra).unwrap();
        }

        checked_inert_rename(held, &candidate, &original_id, &expected_digest).unwrap();
        assert!(exact_namespace_named(held.state, COLLISION));
        assert!(!source.exists());
        assert!(identity(candidate.as_raw_handle(), false).unwrap() == original_id);
        assert_eq!(digest(&candidate).unwrap(), expected_digest);
        assert!(ntfs_write_through(&candidate));

        // Establish a new named no-write witness while candidate still
        // holds DELETE and denies writes, then release DELETE before SQLite.
        let after = witness_for(&dest);
        assert!(PinnedWindowsDirectory::check_owned_file(&after).is_ok());
        assert!(identity(after.as_raw_handle(), false).unwrap() == original_id);
        assert_eq!(digest(&after).unwrap(), expected_digest);
        drop(candidate);
        assert_eq!(
            write_probe(&dest).unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        let renamed_slot = Slot::open(held.state, COLLISION, held.directory_id.0).unwrap();
        assert!(renamed_slot.identity == original_id);
        let reopened = vfs_open(&dest, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(sqlite_main_identity(&reopened).unwrap() == original_id);
        assert_eq!(
            reopened
                .query_row("SELECT value FROM inert", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            7
        );
        reopened.close().unwrap();
        assert_eq!(digest(&after).unwrap(), expected_digest);
        assert!(exact_namespace_named(held.state, COLLISION));
        // Successful live observation on the inert name only: no config,
        // readiness marker, Work writer, or power-loss claim.
        held.verify()
    })
    .unwrap();
}

#[path = "setup_publication.rs"]
mod setup_publication;
