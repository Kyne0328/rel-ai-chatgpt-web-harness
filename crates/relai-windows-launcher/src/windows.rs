#[cfg(feature = "portable-clipboard-turn")]
mod extraction;
#[cfg(all(feature = "portable-clipboard-turn", not(feature = "native-portable-main")))]
pub(crate) use extraction::run as run_portable;
#[cfg(feature = "native-portable-main")]
pub(crate) use extraction::native::run as run_native_portable;
mod image;
mod process;
mod registry;

use crate::ExpectedImage;
#[cfg(not(feature = "portable-clipboard-turn"))]
use crate::StartMode;
use image::PinnedImage;
use relai_config_domain::PinnedWindowsDirectory;
use std::io;
#[cfg(not(feature = "portable-clipboard-turn"))]
use std::{ffi::OsStr, io::Write};

const BOOTSTRAP: &str = "Rel.AI MCP.exe";
#[cfg(not(feature = "portable-clipboard-turn"))]
const ELECTRON: &str = "Rel.AI MCP Electron.exe";
const BACKEND_DIR: &str = "resources/bin/relai-native/desktop-backend";
const BACKEND: &str = "relai-mcp.exe";

pub(super) fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "installed Windows launcher unavailable",
    )
}

#[cfg(not(feature = "portable-clipboard-turn"))]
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
    #[cfg(feature = "clipboard-launcher-turn")]
    return run_measured_main(mode, expected, backend, &launcher, root, &backend_dir);
    #[cfg(not(feature = "clipboard-launcher-turn"))]
    {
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
}

#[cfg(feature = "clipboard-launcher-turn")]
fn profile_digest() -> io::Result<String> {
    use relai_config_domain::ConfigLocation;
    use sha2::{Digest, Sha256};
    use std::{env, path::Path};
    if ["REL_AI_MCP_CONFIG", "REL_AI_MCP_STATE_DIR", "USERPROFILE"]
        .into_iter()
        .any(|key| {
            env::var_os(key)
                .is_some_and(|value| !value.is_empty() && !Path::new(&value).is_absolute())
        })
    {
        return Err(refused());
    }
    let own = ConfigLocation::from_process()?;
    // Exact equality with Main's separately selected absolute Utility
    // spelling. Decode no path or authorization out of the claim hash.
    let absolute = own.absolute_path().to_str().ok_or_else(refused)?;
    Ok(format!("{:x}", Sha256::digest(absolute.as_bytes())))
}

#[cfg(all(
    feature = "clipboard-launcher-turn",
    not(feature = "portable-clipboard-turn")
))]
fn run_measured_main(
    mode: StartMode,
    expected: &ExpectedImage,
    backend: &ExpectedImage,
    launcher: &std::path::Path,
    root: &std::path::Path,
    directory: &std::path::Path,
) -> io::Result<u32> {
    use process::ClipboardRefusalStage;
    use std::cell::Cell;

    let profile = profile_digest().ok();
    let process = process::owned_current_process()?;
    let (mut child, keys, claimed) =
        PinnedWindowsDirectory::with_named_directory(directory, || {
            registry::require_role(root, expected.version)?;
            let electron = PinnedImage::open(&root.join(ELECTRON), expected)?;
            let worker = PinnedImage::open(&directory.join(BACKEND), backend)?;
            let own = PinnedImage::own_launcher(launcher)?;
            own.reconcile(&process).map_err(|error| error.into_io())?;
            let keys = (electron.identity()?, worker.identity()?, own.identity()?);
            let child = process::Child::suspended_main(&electron, root, mode)?;
            child.verify_image(&electron)?;
            registry::require_role(root, expected.version)?;
            let child = child.resume()?;
            let _ = writeln!(
                io::stderr().lock(),
                "RELAI_WINDOWS_INSTALLED_BOOTSTRAP=electron-image-pinned"
            );
            let current = || {
                registry::require_role(root, expected.version).is_ok()
                    && child.verify_running_main(&electron).is_ok()
                    && worker.verify_named().is_ok()
                    && own.reconcile(&process).is_ok()
            };
            // Keep exact measured images through the first claim, including the
            // Main's provenance-only child lifetime (before it can claim).
            let claimed = child.claim_main(profile.as_deref(), &current).is_ok();
            Ok::<_, io::Error>((child, keys, claimed))
        })??;

    // Idle has no installed file pin. Each admitted turn reopens only the
    // original fixed measured images and retains them until final delivery.
    let mut previous = None;
    if claimed {
        while let Ok(true) = child.wait_main_input() {
            // Only the first turn is observed. A later expected withhold
            // must not be logged, or be mistaken for the first write.
            let first_turn = previous.is_none();
            let stage = Cell::new(ClipboardRefusalStage::TurnPackage);
            let turn = PinnedWindowsDirectory::with_named_directory(directory, || {
                registry::require_role(root, expected.version)?;
                let electron = PinnedImage::open(&root.join(ELECTRON), expected)?;
                let worker = PinnedImage::open(&directory.join(BACKEND), backend)?;
                let own = PinnedImage::own_launcher(launcher)?;
                if (electron.identity()?, worker.identity()?, own.identity()?) != keys {
                    return Err(refused());
                }
                let current = || {
                    registry::require_role(root, expected.version).is_ok()
                        && child.verify_running_main(&electron).is_ok()
                        && worker.verify_named().is_ok()
                        && own.reconcile(&process).is_ok()
                        && profile_digest().ok() == profile
                };
                child.relay_main_clipboard(root, &worker, &current, &mut previous, &stage)
            });
            let Ok(Ok(retired)) = turn else {
                if first_turn {
                    stage.get().record();
                }
                break;
            };
            if first_turn && !retired.has_dispatch() {
                stage.get().record();
            }
            // The verified closure dropped all per-turn PE pins, and its
            // directory postcheck recovered the same installed slot. Do
            // not publish the private observation until that slot is free.
            if !retired.publish_after_unpin() {
                break;
            }
        }
    }
    child.close_main_carrier();
    child.wait()
}
