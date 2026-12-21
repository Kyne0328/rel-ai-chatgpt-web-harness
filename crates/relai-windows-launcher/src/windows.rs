mod image;
mod process;
mod registry;

use crate::{ExpectedImage, StartMode};
use image::PinnedImage;
use relai_config_domain::PinnedWindowsDirectory;
use std::{
    ffi::OsStr,
    io::{self, Write},
};

const BOOTSTRAP: &str = "Rel.AI MCP.exe";
const ELECTRON: &str = "Rel.AI MCP Electron.exe";
const BACKEND_DIR: &str = "resources/bin/relai-native/desktop-backend";
const BACKEND: &str = "relai-mcp.exe";

pub(super) fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "installed Windows launcher unavailable",
    )
}

pub(crate) fn run(
    mode: StartMode,
    expected: &ExpectedImage,
    backend: &ExpectedImage,
) -> io::Result<u32> {
    if [
        "PORTABLE_EXECUTABLE_DIR",
        "PORTABLE_EXECUTABLE_FILE",
        "PORTABLE_EXECUTABLE_APP_FILENAME",
    ]
    .into_iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(refused());
    }
    let launcher = std::env::current_exe()?;
    if launcher.file_name() != Some(OsStr::new(BOOTSTRAP)) {
        return Err(refused());
    }
    let root = launcher.parent().ok_or_else(refused)?;
    let backend_dir = root.join(BACKEND_DIR);
    let electron = PinnedWindowsDirectory::with_named_directory(&backend_dir, || {
        registry::require_role(root, expected.version)?;
        // Hold the exact package backend through startup. No later request is
        // authorized by this preflight, and no backend process is started.
        let _backend = PinnedImage::open(&backend_dir.join(BACKEND), backend)?;
        let image = PinnedImage::open(&root.join(ELECTRON), expected)?;
        let mut child = process::Child::suspended(&image, root, mode)?;
        child.verify_image(&image)?;
        // Recheck the matching NSIS registration while the installed root and
        // child are still pinned. Flags never authorize an installed role.
        registry::require_role(root, expected.version)?;
        child.offer_startup_custody()?;
        child.discard_inactive_stdout()?;
        let child = child.resume()?;
        Ok::<_, io::Error>(child)
    })??;
    let _ = writeln!(
        io::stderr().lock(),
        "RELAI_WINDOWS_INSTALLED_BOOTSTRAP=electron-image-pinned"
    );
    // Retain exact Electron process and channel, but not installation file
    // handles after verified process creation. The existing detached updater
    // is not in an Observe Job and can finish after the ordinary desktop exits.
    electron.wait()
}
