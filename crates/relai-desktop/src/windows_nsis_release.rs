//! The running image is an eligible per-user NSIS install, not an update lease.
use relai_config_domain::PinnedWindowsDirectory;
use relai_windows_migration::registration::check_native_release_installation;
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, GetFileInformationByHandle,
};

fn unavailable() -> io::Error {
    io::Error::other("not the installed per-user NSIS release")
}

fn hold(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file remains live and info is the exact initialized Win32 output.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
        || !file.metadata()?.is_file()
    {
        return Err(unavailable());
    }
    PinnedWindowsDirectory::check_owned_file(&file)?;
    Ok(file)
}

pub(super) fn with_installed_role<T>(visit: impl FnOnce() -> T) -> Result<T, ()> {
    if cfg!(debug_assertions) || cfg!(feature = "desktop-smoke") {
        return Err(());
    }
    let version = env!("CARGO_PKG_VERSION");
    let install = check_native_release_installation(version).map_err(|_| ())?;
    let executable = install.join("Rel.AI MCP.exe");
    if std::env::current_exe().ok().as_deref() != Some(executable.as_path()) {
        return Err(());
    }
    PinnedWindowsDirectory::with_owned_profile(&install, |physical, _| {
        let _exe = hold(&physical.join("Rel.AI MCP.exe"))?;
        let _uninstaller = hold(&physical.join("Uninstall Rel.AI MCP.exe"))?;
        let value = visit();
        if check_native_release_installation(version).ok().as_ref() != Some(&install) {
            return Err(unavailable());
        }
        Ok(value)
    })
    .map_err(|_| ())
}
