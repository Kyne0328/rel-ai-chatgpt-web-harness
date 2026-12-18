//! Retire only byte-verified files from the installer-owned stock recovery
//! directory. An unknown, missing, changed or indirect entry refuses the
//! entire preflight. No external program or recursive deletion is used.
use crate::{
    CheckError, Inventory,
    activate::{
        ActivationError, DEFAULT_FOLDER, RECOVERY_FOLDER, fixed_programs_folder, open_source,
    },
    is_indirect, path_key, pin_ancestors, verify_tree,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs, io,
    mem::size_of,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FileDispositionInfo, SetFileInformationByHandle,
    },
};

#[derive(Debug)]
pub enum RetirementError {
    Ownership(CheckError),
    Directory(ActivationError),
    Retained(io::Error),
}
impl From<CheckError> for RetirementError {
    fn from(error: CheckError) -> Self {
        Self::Ownership(error)
    }
}
impl From<ActivationError> for RetirementError {
    fn from(error: ActivationError) -> Self {
        Self::Directory(error)
    }
}
impl From<io::Error> for RetirementError {
    fn from(error: io::Error) -> Self {
        Self::Retained(error)
    }
}

fn verified_file(path: &Path, size: u64, digest: &str) -> Result<fs::File, RetirementError> {
    let mut file = fs::OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || is_indirect(&info) || info.len() != size {
        return Err(CheckError::FileMismatch.into());
    }
    let mut sha = Sha256::new();
    if io::copy(&mut file, &mut sha)? != size || format!("{:x}", sha.finalize()) != digest {
        return Err(CheckError::FileMismatch.into());
    }
    Ok(file)
}

fn dispose(file: fs::File) -> Result<(), RetirementError> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this is the verified object's live DELETE handle, not a path.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // Closing the exact handle completes its disposition.
    drop(file);
    Ok(())
}

/// Call only after confirming native registration was published. Both
/// inventories must have been authenticated by this installer.
pub fn retire_verified_stock(
    programs: &Path,
    stock: &Inventory,
    native: &Inventory,
) -> Result<(), RetirementError> {
    retire_verified_tree(programs, stock, native, RECOVERY_FOLDER)
}

#[cfg(feature = "native-predecessor-fixture")]
pub fn retire_verified_native_fixture(
    programs: &Path,
    prior: &Inventory,
    next: &Inventory,
) -> Result<(), RetirementError> {
    retire_verified_tree(programs, prior, next, crate::activate::NATIVE_RECOVERY_FOLDER)
}

fn retire_verified_tree(
    programs: &Path,
    stock: &Inventory,
    native: &Inventory,
    recovery_name: &str,
) -> Result<(), RetirementError> {
    fixed_programs_folder(programs)?;
    let _ancestors = pin_ancestors(programs)?;
    verify_tree(&programs.join(DEFAULT_FOLDER), native)?;
    let recovery = programs.join(recovery_name);
    let mut directories = vec![open_source(&recovery)?];
    let mut pending = vec![(recovery, String::new())];
    let mut files = Vec::with_capacity(stock.files.len());
    let mut file_keys = BTreeSet::new();
    let mut directory_keys = BTreeSet::new();
    while let Some((path, prefix)) = pending.pop() {
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let leaf = entry
                .file_name()
                .into_string()
                .map_err(|_| CheckError::InvalidLayout)?;
            let relative = if prefix.is_empty() {
                leaf
            } else {
                format!("{prefix}/{leaf}")
            };
            let key = path_key(&relative).ok_or(CheckError::InvalidLayout)?;
            let path = entry.path();
            let info = fs::symlink_metadata(&path)?;
            if is_indirect(&info) {
                return Err(CheckError::InvalidLayout.into());
            }
            if info.is_dir() {
                if !stock.directories.contains(&key) || !directory_keys.insert(key.clone()) {
                    return Err(CheckError::UnknownMember.into());
                }
                directories.push(open_source(&path)?);
                pending.push((path, key));
            } else {
                let (size, sha) = stock.files.get(&key).ok_or(CheckError::UnknownMember)?;
                if !file_keys.insert(key) {
                    return Err(CheckError::UnknownMember.into());
                }
                files.push(verified_file(&path, *size, sha)?);
            }
        }
    }
    if file_keys.len() != stock.files.len() || directory_keys.len() != stock.directories.len() {
        return Err(CheckError::MissingMember.into());
    }
    // Nothing was removed during preflight. First release the exact files;
    // process directories bottom-up and only when Windows says they are empty.
    for file in files {
        dispose(file)?;
    }
    for directory in directories.into_iter().rev() {
        dispose(directory)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Fixture;

    fn receipt(path: &str, data: &[u8], dirs: &[&str]) -> Inventory {
        let json = serde_json::json!({"schemaVersion":1,"directories":dirs,"files":[
            {"path":path,"size":data.len(),"sha256":format!("{:x}",Sha256::digest(data))}
        ]});
        crate::parse(json.to_string().as_bytes()).unwrap()
    }

    fn exercise(extra: bool) {
        let fixture = Fixture::new();
        let parent = fixture.0.join("Programs");
        let active = parent.join(DEFAULT_FOLDER);
        let recovery = parent.join(RECOVERY_FOLDER);
        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(recovery.join("payload")).unwrap();
        fs::write(active.join("native.txt"), b"native").unwrap();
        fs::write(recovery.join("payload/old.txt"), b"stock").unwrap();
        if extra {
            fs::write(recovery.join("leave.txt"), b"private").unwrap();
        }
        let result = retire_verified_stock(
            &parent,
            &receipt("payload/old.txt", b"stock", &["payload"]),
            &receipt("native.txt", b"native", &[]),
        );
        let active_contents = fs::read(active.join("native.txt")).unwrap();
        let retained = recovery.exists();
        let extra_contents = fs::read(recovery.join("leave.txt")).ok();
        let old_contents = fs::read(recovery.join("payload/old.txt")).ok();
        for file in [
            active.join("native.txt"),
            recovery.join("leave.txt"),
            recovery.join("payload/old.txt"),
        ] {
            let _ = fs::remove_file(file);
        }
        for dir in [active, recovery.join("payload"), recovery, parent] {
            let _ = fs::remove_dir(dir);
        }
        assert_eq!(active_contents, b"native");
        if extra {
            assert!(
                matches!(
                    result,
                    Err(RetirementError::Ownership(CheckError::UnknownMember))
                ),
                "{result:?}"
            );
            assert_eq!(extra_contents.as_deref(), Some(&b"private"[..]));
            assert_eq!(old_contents.as_deref(), Some(&b"stock"[..]));
        } else {
            assert!(result.is_ok(), "{result:?}");
            assert!(!retained);
        }
    }

    #[test]
    fn retires_only_the_closed_stock_tree() {
        exercise(false);
    }
    #[test]
    fn leaves_all_files_intact_when_inventory_contains_an_extra_entry() {
        exercise(true);
    }
}
