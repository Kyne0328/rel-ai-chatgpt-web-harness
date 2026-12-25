//! Hold and reconcile one exact package member. The no-delete/read-only
//! file pin and NTFS ancestor check are the existing migration invariants;
//! the retained process image check is the installed Observe custody primitive.
use super::{refused, registry::same_ordinal};
use crate::ExpectedImage;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read},
    mem::{size_of, zeroed},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::MAX_PATH,
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_STANDARD_INFO, FileIdInfo, FileStandardInfo,
        GetFileInformationByHandleEx, GetFinalPathNameByHandleW, VOLUME_NAME_DOS, VOLUME_NAME_NT,
    },
    System::Threading::{PROCESS_NAME_NATIVE, QueryFullProcessImageNameW},
};

const PATH_LIMIT: usize = 32_768;

fn file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileKey(u64, [u8; 16]);
fn file_key(file: &File) -> io::Result<FileKey> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refused());
    }
    // SAFETY: the output structures match the requested Windows information class.
    unsafe {
        let mut id: FILE_ID_INFO = zeroed();
        let mut facts: FILE_STANDARD_INFO = zeroed();
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) == 0
            || GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStandardInfo,
                (&raw mut facts).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            ) == 0
            || facts.NumberOfLinks != 1
            || id.FileId.Identifier.iter().all(|n| *n == 0)
        {
            return Err(refused());
        }
        Ok(FileKey(id.VolumeSerialNumber, id.FileId.Identifier))
    }
}

fn final_file_path(file: &File, flags: u32) -> io::Result<String> {
    let mut name = vec![0; PATH_LIMIT];
    // SAFETY: a held file and a writable output buffer of the specified size.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            flags,
        )
    } as usize;
    if length == 0 || length >= name.len() {
        return Err(refused());
    }
    String::from_utf16(&name[..length]).map_err(|_| refused())
}

fn native_file_path(file: &File, name_flags: u32) -> io::Result<String> {
    let native = final_file_path(file, VOLUME_NAME_NT | name_flags)?;
    if !native.starts_with(r"\Device\HarddiskVolume") {
        return Err(refused());
    }
    Ok(native)
}

fn launch_file_path(file: &File, original: &Path) -> io::Result<PathBuf> {
    let dos = final_file_path(file, VOLUME_NAME_DOS | FILE_NAME_NORMALIZED)?;
    let ordinary = dos.strip_prefix(r"\\?\").ok_or_else(refused)?;
    let Some(Component::Prefix(prefix)) = original.components().next() else {
        return Err(refused());
    };
    let (drive, verbatim_input) = match prefix.kind() {
        Prefix::Disk(drive) => (drive, false),
        Prefix::VerbatimDisk(drive) => (drive, true),
        _ => return Err(refused()),
    };
    let [
        normalized_drive @ (b'A'..=b'Z' | b'a'..=b'z'),
        b':',
        b'\\',
        _,
        ..,
    ] = ordinary.as_bytes()
    else {
        return Err(refused());
    };
    if !drive.eq_ignore_ascii_case(normalized_drive) {
        return Err(refused());
    }
    // Preserve the conventional Win32 spelling for ordinary callers that
    // fit MAX_PATH. Never turn a namespace/UNC/device spelling into one.
    Ok(PathBuf::from(
        if verbatim_input || ordinary.encode_utf16().count() >= MAX_PATH as usize {
            &dos
        } else {
            ordinary
        },
    ))
}

pub(super) enum ReconcileFailure {
    NamedIdentity(io::Error),
    KernelQuery,
    NativeEncoding,
    NativeName,
    #[cfg(test)]
    OpenedSpelling,
}

impl ReconcileFailure {
    pub(super) fn into_io(self) -> io::Error {
        match self {
            Self::NamedIdentity(error) => error,
            _ => refused(),
        }
    }
}

pub(super) struct PinnedImage {
    path: PathBuf,
    launch: PathBuf,
    file: File,
    key: FileKey,
    native: String,
    #[cfg(feature = "clipboard-launcher-turn")]
    measured_sha256: Option<String>,
}
impl PinnedImage {
    pub(super) fn open(path: &Path, expected: &ExpectedImage) -> io::Result<Self> {
        let mut file = file(path)?;
        let key = file_key(&file)?;
        let length = file.metadata()?.len();
        if length != expected.bytes {
            return Err(refused());
        }
        let mut digest = Sha256::new();
        let count = io::copy(&mut (&mut file).take(length + 1), &mut digest)?;
        let measured_sha256 = format!("{:x}", digest.finalize());
        if count != length || measured_sha256 != expected.sha256 {
            return Err(refused());
        }
        let native = native_file_path(&file, FILE_NAME_NORMALIZED)?;
        let launch = launch_file_path(&file, path)?;
        Ok(Self {
            path: path.to_owned(),
            launch,
            file,
            key,
            native,
            #[cfg(feature = "clipboard-launcher-turn")]
            measured_sha256: Some(measured_sha256),
        })
    }

    // A broker generation pins only its own fixed installed launcher name.
    // Never call this with a peer/report/request path.
    #[cfg(feature = "clipboard-launcher-turn")]
    pub(super) fn own_launcher(path: &Path) -> io::Result<Self> {
        let file = file(path)?;
        let key = file_key(&file)?;
        let native = native_file_path(&file, FILE_NAME_NORMALIZED)?;
        let launch = launch_file_path(&file, path)?;
        Ok(Self {
            path: path.to_owned(),
            launch,
            file,
            key,
            native,
            measured_sha256: None,
        })
    }

    #[cfg(feature = "clipboard-launcher-turn")]
    pub(super) fn identity(&self) -> io::Result<FileKey> {
        self.verify_named()?;
        Ok(self.key)
    }

    #[cfg(feature = "clipboard-launcher-turn")]
    pub(super) fn measured_sha256(&self) -> io::Result<&str> {
        self.verify_named()?;
        self.measured_sha256.as_deref().ok_or_else(refused)
    }

    pub(super) fn launch_path(&self) -> io::Result<&Path> {
        // CreateProcessW may report the spelling supplied at launch, even
        // when an 8.3 alias opened the exact same archived file. Use the
        // normalized name from our held handle, not the child's image name.
        self.verify_named()?;
        Ok(&self.launch)
    }

    pub(super) fn verify_named(&self) -> io::Result<()> {
        if file_key(&self.file)? != self.key
            || file_key(&file(&self.path)?)? != self.key
            || (self.launch != self.path && file_key(&file(&self.launch)?)? != self.key)
        {
            return Err(refused());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn same_pinned_image(&self, other: &Self) -> bool {
        self.key == other.key && same_ordinal(OsStr::new(&self.native), OsStr::new(&other.native))
    }

    // Hold the package ancestry and this no-write/no-delete image through
    // process creation, and reconcile the still-held kernel process object.
    pub(super) fn reconcile(&self, process: &OwnedHandle) -> Result<(), ReconcileFailure> {
        self.verify_named()
            .map_err(ReconcileFailure::NamedIdentity)?;
        let mut name = vec![0; PATH_LIMIT];
        let mut length = name.len() as u32;
        // SAFETY: live kernel process handle and bounded output storage.
        if unsafe {
            QueryFullProcessImageNameW(
                process.as_raw_handle(),
                PROCESS_NAME_NATIVE,
                name.as_mut_ptr(),
                &mut length,
            )
        } == 0
            || length == 0
            || length as usize >= name.len()
        {
            return Err(ReconcileFailure::KernelQuery);
        }
        let actual = String::from_utf16(&name[..length as usize])
            .map_err(|_| ReconcileFailure::NativeEncoding)?;
        if !same_ordinal(OsStr::new(&actual), OsStr::new(&self.native)) {
            // Observe the opened spelling of the exact same held file only
            // after a refusal. Never reopen a process-reported path and never
            // use this spelling to admit a process.
            #[cfg(test)]
            if native_file_path(
                &self.file,
                windows_sys::Win32::Storage::FileSystem::FILE_NAME_OPENED,
            )
            .is_ok_and(|opened| same_ordinal(OsStr::new(&actual), OsStr::new(&opened)))
            {
                return Err(ReconcileFailure::OpenedSpelling);
            }
            return Err(ReconcileFailure::NativeName);
        }
        Ok(())
    }
}
