//! Private prepare-only continuation for the Windows first-run owner.
//! The fixed name is never advertised or entered by current local startup.
//! The protected DACL on the created directory and leaves grants full access
//! to the token user, Local System and built-in Administrators. Retained handles
//! pin those names, not all in-place changes by those principals. The bundled
//! SQLite DELETE journal uses its own path-based open and is not covered by the
//! main file's NOFOLLOW or identity proof. This is not an activation boundary.
use super::*;
use relai_config_domain::PinnedWindowsDirectory;
use relai_work::writer_lifetime::{
    WINDOWS_FRESH_WORK_DATABASE_NAME, WINDOWS_FRESH_WORK_SLOT_NAME, WindowsPreparedWorkStage,
    with_prepared_fresh_work_stage,
};
use std::{fs, io, ptr::null};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{GENERIC_READ, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Storage::FileSystem::{FILE_STANDARD_INFO, FILE_TRAVERSE, FileStandardInfo, SYNCHRONIZE},
        System::{IO::IO_STATUS_BLOCK, WindowsProgramming::FILE_CREATED},
    },
};

const DIRECTORY: &str = ".relai-work-setup-v2";
const REFUSED: &str = "Windows unpublished Work setup could not establish exclusive fresh custody";

fn refuse<T>(_: T) -> io::Error {
    io::Error::other(REFUSED)
}

fn create_owned_entry(
    parent: &File,
    leaf: &str,
    descriptor: &SecurityDescriptor,
) -> io::Result<File> {
    let (access, file_attributes, kind) = match leaf {
        DIRECTORY => (
            FILE_READ_ATTRIBUTES | FILE_TRAVERSE | READ_CONTROL | SYNCHRONIZE,
            0,
            FILE_DIRECTORY_FILE,
        ),
        WINDOWS_FRESH_WORK_SLOT_NAME | WINDOWS_FRESH_WORK_DATABASE_NAME => (
            GENERIC_READ | GENERIC_WRITE | READ_CONTROL | SYNCHRONIZE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_NON_DIRECTORY_FILE,
        ),
        _ => return Err(refuse(())),
    };
    let mut units: Vec<_> = OsStr::new(leaf).encode_wide().collect();
    let bytes = u16::try_from(units.len() * 2).map_err(refuse)?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: descriptor
            .0
            .cast::<windows_sys::Win32::Security::SECURITY_DESCRIPTOR>(),
        SecurityQualityOfService: null(),
    };
    let mut result = IO_STATUS_BLOCK::default();
    let mut raw = null_mut();
    // SAFETY: all storage is live; the fixed single NT name is relative to
    // the retained parent, and FILE_CREATE never opens an existing leaf.
    // Do not create through a pathname while the new directory may still
    // be empty. Each leaf is also relative to its retained parent handle.
    // The returned handle is non-delete-sharing and is never reopened here.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            access,
            &attributes,
            &mut result,
            null(),
            file_attributes,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status < 0 || raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(refuse(status));
    }
    // SAFETY: NtCreateFile succeeded and returned one owned HANDLE.
    let entry = unsafe { File::from_raw_handle(raw) };
    if result.Information != FILE_CREATED as usize
        || handle_basic(&entry).map_err(refuse)?.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(refuse(()));
    }
    verify_private_acl(&entry).map_err(refuse)?;
    Ok(entry)
}

fn create_leaf(parent: &File, leaf: &str, descriptor: &SecurityDescriptor) -> io::Result<File> {
    if !matches!(
        leaf,
        WINDOWS_FRESH_WORK_SLOT_NAME | WINDOWS_FRESH_WORK_DATABASE_NAME
    ) {
        return Err(refuse(()));
    }
    let entry = create_owned_entry(parent, leaf, descriptor)?;
    verify_regular_name(&entry)?;
    Ok(entry)
}

pub(super) struct UnpublishedStage<'a> {
    physical: &'a Path,
    database: &'a File,
    slot: &'a File,
    directory: &'a File,
    exclusion: &'a WindowsPreparedWorkStage<'a>,
}

fn verify_regular_name(file: &File) -> io::Result<()> {
    let mut standard = FILE_STANDARD_INFO::default();
    // SAFETY: the opened handle and the exact-size POD out parameter are live.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&mut standard as *mut FILE_STANDARD_INFO).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } == 0
        || standard.Directory
        || standard.DeletePending
        || standard.NumberOfLinks != 1
    {
        return Err(refuse(()));
    }
    Ok(())
}

impl UnpublishedStage<'_> {
    pub(super) fn verify(&self) -> io::Result<()> {
        self.exclusion.verify().map_err(refuse)?;
        verify_private_acl(self.directory).map_err(refuse)?;
        let directory = file_identity(self.directory).map_err(refuse)?;
        for (leaf, file) in [
            (WINDOWS_FRESH_WORK_SLOT_NAME, self.slot),
            (WINDOWS_FRESH_WORK_DATABASE_NAME, self.database),
        ] {
            let named = open_existing(&self.physical.join(leaf)).map_err(refuse)?;
            verify_private_acl(file).map_err(refuse)?;
            verify_regular_name(file)?;
            let actual = file_identity(file).map_err(refuse)?;
            if actual.volume_serial != directory.volume_serial
                || actual != file_identity(&named).map_err(refuse)?
            {
                return Err(refuse(()));
            }
        }
        let mut known = [false; 2];
        for entry in fs::read_dir(self.physical)? {
            let name = entry?.file_name();
            let index = if name == WINDOWS_FRESH_WORK_SLOT_NAME {
                0
            } else if name == WINDOWS_FRESH_WORK_DATABASE_NAME {
                1
            } else {
                return Err(refuse(()));
            };
            if std::mem::replace(&mut known[index], true) {
                return Err(refuse(()));
            }
        }
        if known != [true; 2]
            || self.slot.metadata()?.len() != 0
            || self.database.metadata()?.len() == 0
        {
            return Err(refuse(()));
        }
        Ok(())
    }
}

pub(super) fn with_prepared_work_stage<T>(
    parent: &Path,
    visit: impl for<'hold> FnOnce(&UnpublishedStage<'hold>) -> io::Result<T>,
) -> io::Result<T> {
    validate_local_setup_root(parent).map_err(refuse)?;
    let descriptor = SecurityDescriptor::current_user_private().map_err(refuse)?;
    let state = parent.join(DIRECTORY);
    PinnedWindowsDirectory::with_owned_profile(parent, |_, owner| {
        let directory = create_owned_entry(owner, DIRECTORY, &descriptor)?;
        PinnedWindowsDirectory::with_owned_profile(&state, |physical, observed| {
            if file_identity(&directory).map_err(refuse)?
                != file_identity(observed).map_err(refuse)?
                || fs::read_dir(physical)?.next().is_some()
            {
                return Err(refuse(()));
            }
            let slot = create_leaf(&directory, WINDOWS_FRESH_WORK_SLOT_NAME, &descriptor)?;
            let database = create_leaf(&directory, WINDOWS_FRESH_WORK_DATABASE_NAME, &descriptor)?;
            with_prepared_fresh_work_stage(&state, &directory, &slot, &database, |exclusion| {
                let prepared = UnpublishedStage {
                    physical,
                    database: &database,
                    slot: &slot,
                    directory: &directory,
                    exclusion,
                };
                prepared.verify()?;
                let result = visit(&prepared);
                prepared.verify()?;
                result
            })
            .map_err(refuse)?
        })
    })
    // Any partial private stage is deliberately left unpublished. The
    // create-new directory gate refuses it on every later attempt.
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use relai_work::writer_lifetime::{with_existing_exclusion, with_existing_producer};
    use std::sync::{Arc, Barrier};

    fn assert_producer_excluded(state: &Path) {
        assert_eq!(
            with_existing_producer(state, |_| panic!("prepared stage must exclude a producer")),
            Err::<(), _>("WORK_WRITER_COHORT_BUSY"),
        );
    }

    fn private_parent(fixture: &tempfile::TempDir) -> PathBuf {
        let parent = fixture.path().join("controlled");
        let mut descriptor = SecurityDescriptor::current_user_private().unwrap();
        create_private_directory(&parent, &mut descriptor).unwrap();
        parent
    }

    pub(crate) fn fresh_work_stage_has_only_pinned_schema_and_empty_lifetime() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = private_parent(&fixture);
        let state = parent.join(DIRECTORY);
        with_prepared_work_stage(&parent, |stage| {
            assert_producer_excluded(&state);
            let stage_name = state.join(WINDOWS_FRESH_WORK_DATABASE_NAME);
            let slot_name = state.join(WINDOWS_FRESH_WORK_SLOT_NAME);
            assert!(fs::rename(&state, parent.join("moved")).is_err());
            assert!(fs::rename(&stage_name, state.join("other.sqlite")).is_err());
            assert!(fs::remove_file(&slot_name).is_err());
            let descriptor = SecurityDescriptor::current_user_private().unwrap();
            for leaf in [
                WINDOWS_FRESH_WORK_SLOT_NAME,
                WINDOWS_FRESH_WORK_DATABASE_NAME,
            ] {
                assert!(create_leaf(stage.directory, leaf, &descriptor).is_err());
            }
            assert!(!state.join("durable-state.sqlite").exists());
            assert!(!state.join("config.json").exists());
            assert!(!state.join(".env").exists());
            assert!(!state.join("connection.json").exists());
            stage.verify()
        })
        .unwrap();
        with_existing_exclusion(&state, |held| held.verify()).unwrap();
        assert!(
            with_prepared_work_stage::<()>(&parent, |_| panic!("cannot reuse completed stage"))
                .is_err()
        );
    }

    pub(crate) fn fresh_work_stage_refuses_orphan_and_racing_creator() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = private_parent(&fixture);
        let state = parent.join(DIRECTORY);
        let mut sd = SecurityDescriptor::current_user_private().unwrap();
        create_private_directory(&state, &mut sd).unwrap();
        let orphan = state.join(WINDOWS_FRESH_WORK_DATABASE_NAME);
        fs::write(&orphan, b"unrelated fixture bytes").unwrap();
        assert!(
            with_prepared_work_stage::<()>(&parent, |_| panic!("cannot adopt private orphan"))
                .is_err()
        );
        assert_eq!(fs::read(&orphan).unwrap(), b"unrelated fixture bytes");
        assert!(!state.join(WINDOWS_FRESH_WORK_SLOT_NAME).exists());
        fs::remove_file(orphan).unwrap();
        fs::remove_dir(&state).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let calls: Vec<_> = (0..2)
            .map(|_| {
                let parent = parent.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let state = parent.join(DIRECTORY);
                    let result = with_prepared_work_stage::<()>(&parent, |stage| {
                        assert_producer_excluded(&state);
                        stage.verify()?;
                        Err(io::Error::from(io::ErrorKind::Interrupted))
                    });
                    result.unwrap_err().kind()
                })
            })
            .collect();
        assert_eq!(
            calls
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|kind| *kind == io::ErrorKind::Interrupted)
                .count(),
            1,
            "exactly one creator reaches the rejecting visit"
        );
        // A visitor error is returned only after its original exclusion is
        // rechecked and dropped. The exact same empty slot is usable again.
        with_existing_exclusion(&state, |held| held.verify()).unwrap();
    }
}
