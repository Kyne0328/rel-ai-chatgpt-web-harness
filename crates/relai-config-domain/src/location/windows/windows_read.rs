//! Shared bounded file reads over the same anchored NTFS handles as Doctor.
use super::{Directory, component, identity, invalid_path, nt_open, nt_open_with_sharing, stamp};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_DATA, FILE_TRAVERSE, GetFinalPathNameByHandleW, VOLUME_NAME_NT,
};

const MAX_COMPONENTS: usize = 128;
const MAX_READ_BYTES: u64 = 96 * 1024;
const MAX_SNAPSHOT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SNAPSHOT_PREFIX_BYTES: usize = 8_000;

pub struct PinnedWindowsDirectory {
    owner_path: PathBuf,
    root: OwnedHandle,
}

impl PinnedWindowsDirectory {
    /// Hold each directory name with no delete sharing across a short native
    /// directory-only operation. Reparse points and remote drives are refused.
    pub fn with_named_directory<T>(configured: &Path, visit: impl FnOnce() -> T) -> io::Result<T> {
        let _held = Directory::open(configured, false)?;
        Ok(visit())
    }

    /// Supply only an owner-checked local profile. Hold each directory name against
    /// replacement and use a volume GUID path (not a mutable drive mapping) for
    /// fixed-file operations. The handle is read-only; this grants no access itself.
    pub fn with_owned_profile<T>(
        profile: &Path,
        visit: impl FnOnce(&Path, &File) -> io::Result<T>,
    ) -> io::Result<T> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Storage::FileSystem::VOLUME_NAME_GUID;
        let held = Directory::open(profile, true)?;
        let mut name = vec![0u16; 32768];
        let n = unsafe {
            GetFinalPathNameByHandleW(
                held.leaf().as_raw_handle(),
                name.as_mut_ptr(),
                name.len() as u32,
                VOLUME_NAME_GUID,
            )
        } as usize;
        if n == 0 || n >= name.len() {
            return Err(invalid_path());
        }
        let physical = PathBuf::from(std::ffi::OsString::from_wide(&name[..n]));
        let borrowed = File::from(held.leaf().try_clone()?);
        let result = visit(&physical, &borrowed)?;
        if Directory::open(profile, true)?.identities()? != held.identities()? {
            return Err(invalid_path());
        }
        Ok(result)
    }
    /// Validate an already-open file; never open names or change any ACL.
    pub fn check_owned_file(file: &File) -> io::Result<()> {
        super::controlled(file)
    }

    /// Pin an already-selected local workspace; this does not grant names.
    pub fn pin(configured: &Path) -> io::Result<Self> {
        if !configured.is_absolute() {
            return Err(invalid_path());
        }
        // Inspect the owner-provided path directly, without canonicalizing
        // away a junction. The short-lived traverse pins directory names.
        let checked = Directory::open(configured, false)?;
        let leaf = configured.file_name().ok_or_else(invalid_path)?;
        let dir = checked
            .0
            .get(checked.0.len().checked_sub(2).ok_or_else(invalid_path)?)
            .ok_or_else(invalid_path)?;
        let units = component(leaf)?;
        let root = nt_open_with_sharing(Some(dir), units.clone(), true, FILE_TRAVERSE, true)?;
        if identity(checked.leaf())? != identity(&root)? || !named_as(&root, &units)? {
            return Err(invalid_path());
        }
        Ok(Self {
            owner_path: configured.to_owned(),
            root,
        })
    }

    /// Read only a caller-verified granted label. Never open absolute paths,
    /// names via the working directory, named streams or short-name aliases.
    pub fn read(&self, granted: &str, limit: u64) -> io::Result<Vec<u8>> {
        if !(1..=MAX_READ_BYTES).contains(&limit) {
            return Err(invalid_path());
        }
        self.with_stable_file(granted, limit, |file, len| {
            let mut bytes = Vec::new();
            file.take(limit + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != len {
                return Err(io::Error::other("File changed during Read."));
            }
            Ok(bytes)
        })
    }

    /// Observe only the bounded snapshot prefix of an exact granted label.
    /// The total stable file length is returned separately from its prefix.
    pub fn read_snapshot_prefix(
        &self,
        granted: &str,
        file_limit: u64,
        prefix_limit: usize,
    ) -> io::Result<(Vec<u8>, u64)> {
        if !(1..=MAX_SNAPSHOT_FILE_BYTES).contains(&file_limit)
            || !(1..=MAX_SNAPSHOT_PREFIX_BYTES).contains(&prefix_limit)
        {
            return Err(invalid_path());
        }
        self.with_stable_file(granted, file_limit, |file, len| {
            let mut prefix = vec![0; len.min(prefix_limit as u64) as usize];
            file.read_exact(&mut prefix)?;
            Ok((prefix, len))
        })
    }

    fn with_stable_file<T>(
        &self,
        granted: &str,
        limit: u64,
        consume: impl FnOnce(&mut File, u64) -> io::Result<T>,
    ) -> io::Result<T> {
        if granted.len() > 4096 {
            return Err(invalid_path());
        }
        let parts = granted
            .split('/')
            .map(|name| {
                if matches!(name, "." | "..") {
                    return Err(invalid_path());
                }
                component(OsStr::new(name))
            })
            .collect::<io::Result<Vec<_>>>()?;
        if !(1..=MAX_COMPONENTS).contains(&parts.len()) {
            return Err(invalid_path());
        }
        let anchor = Directory::open(&self.owner_path, false)?;
        if identity(anchor.leaf())? != identity(&self.root)? {
            return Err(invalid_path());
        }
        let mut pins = Vec::new();
        for dir in &parts[..parts.len() - 1] {
            let parent = pins.last().unwrap_or_else(|| anchor.leaf());
            let opened = nt_open(Some(parent), dir.clone(), true, FILE_TRAVERSE)?;
            if !named_as(&opened, dir)? {
                return Err(invalid_path());
            }
            pins.push(opened);
        }
        let parent = pins.last().unwrap_or_else(|| anchor.leaf());
        let leaf = parts.last().expect("nonempty checked");
        let open = || -> io::Result<OwnedHandle> {
            let file = nt_open(Some(parent), leaf.clone(), false, FILE_READ_DATA)?;
            if !named_as(&file, leaf)? {
                return Err(invalid_path());
            }
            Ok(file)
        };
        let handle = open()?;
        let expected = stamp(&handle)?;
        if expected.4 as u64 > limit {
            return Err(io::Error::other("File exceeds the ordinary Read limit."));
        }
        let mut file = File::from(handle);
        let result = consume(&mut file, expected.4 as u64)?;
        if stamp(&file)? != expected || stamp(&open()?)? != expected {
            return Err(io::Error::other("File changed during Read."));
        }
        // Detect remapped drives and replacement of the original workspace path
        // before returning bytes. The request never controls this path.
        if Directory::open(&self.owner_path, false)?.identities()? != anchor.identities()? {
            return Err(invalid_path());
        }
        Ok(result)
    }
}

fn named_as(handle: &OwnedHandle, expected: &[u16]) -> io::Result<bool> {
    // The labels and traversal depth are already bounded; never allocate an OS
    // requested arbitrary length or accept a short-name alias on truncation.
    let mut buf = vec![0_u16; 32768];
    // SAFETY: live file handle, fixed writable buffer and standard NT normalized
    // name output. This obtains metadata; it does not reopen the written name.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            handle.as_raw_handle(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            VOLUME_NAME_NT,
        )
    } as usize;
    if len == 0 || len >= buf.len() {
        return Err(invalid_path());
    }
    Ok(buf[..len].rsplit(|unit| *unit == 92).next() == Some(expected))
}
