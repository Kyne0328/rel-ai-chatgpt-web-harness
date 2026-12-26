//! Native Portable mode of the existing measured Windows launcher.
use super::{OwnedHandle, live_parent, no_updater};
use crate::windows::{PinnedImage, PinnedWindowsDirectory, process, refused};
use crate::{ExpectedImage, portable};
use relai_config_domain::ConfigLocation;
use sha2::{Digest, Sha256};
use std::{ffi::OsStr, io, os::windows::io::AsRawHandle, path::Path};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{GetCurrentProcess, WaitForSingleObject},
};

const OWNER: &str = "relai-portable-owner.exe";
const DESKTOP: &str = "Rel.AI MCP.exe";

fn live(process: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn wrapper_image(process: &OwnedHandle) -> io::Result<PinnedImage> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows_sys::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: the path comes from the original held kernel parent, not env.
    if unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut len,
        )
    } == 0
        || len == 0
        || len as usize >= path.len()
    {
        return Err(refused());
    }
    let path = PathBuf::from(OsString::from_wide(&path[..len as usize]));
    let image = PinnedImage::own_launcher(&path)?;
    image.reconcile(process).map_err(|error| error.into_io())?;
    Ok(image)
}

fn epoch(source: &ConfigLocation) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(source.windows_portable_restart_epoch().ok()?)
    ))
}

pub(crate) fn run(expected: &ExpectedImage, mcp: &ExpectedImage) -> io::Result<u32> {
    let tail =
        portable::native_application_tail(std::env::args_os().skip(1)).ok_or_else(refused)?;
    let launcher = std::env::current_exe()?;
    if launcher.file_name() != Some(OsStr::new(OWNER)) {
        return Err(refused());
    }
    let root = launcher.parent().ok_or_else(refused)?;
    if !root
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|leaf| leaf.len() == 44 && leaf.starts_with("RelAI-{") && leaf.ends_with('}'))
    {
        return Err(refused());
    }
    // Retain the original NSIS process throughout ExecWait. A filename
    // supplied in argv, a user override, or a guessed parent ID is not used.
    let wrapper = live_parent(unsafe { GetCurrentProcess() })?;
    let outer = wrapper_image(&wrapper)?;
    let process = process::owned_current_process()?;
    let source = ConfigLocation::from_process()?;
    let profile = format!(
        "{:x}",
        Sha256::digest(source.windows_portable_claim()?.as_bytes())
    );
    PinnedWindowsDirectory::with_owned_profile(root, |_, _| {
        let desktop = PinnedImage::open(&root.join(DESKTOP), expected)?;
        let mcp = PinnedImage::open(&root.join("mcp/relai-mcp.exe"), mcp)?;
        let owner = PinnedImage::own_launcher(&launcher)?;
        let pinned = || {
            live(&wrapper)
                && outer.reconcile(&wrapper).is_ok()
                && no_updater(root)
                && desktop.verify_named().is_ok()
                && mcp.verify_named().is_ok()
                && owner.reconcile(&process).is_ok()
        };
        let mut successor = None;
        loop {
            let spawn_once = || {
                if !pinned() {
                    return Err(refused());
                }
                // The exact original opaque tail is immutable across generations.
                let child = process::Child::suspended_portable(&desktop, root, &tail)?;
                child.verify_image(&desktop)?;
                if !pinned() {
                    return Err(refused());
                }
                let child = child.resume()?;
                // The successor independently checks the old epoch from the
                // launcher's private claim before it starts its service.
                child.claim_main(Some(&profile), successor.as_deref(), &|| {
                    pinned()
                        && child.verify_running_main(&desktop).is_ok()
                        && successor
                            .as_ref()
                            .is_none_or(|saved| epoch(&source).as_ref() == Some(saved))
                })?;
                Ok(child)
            };
            let mut child = if let Some(saved) = &successor {
                source.with_windows_portable_restart_epoch(|held| {
                    if format!("{:x}", Sha256::digest(held.as_bytes())) != *saved {
                        return Err(refused());
                    }
                    spawn_once()
                })?
            } else {
                spawn_once()?
            };
            let current = || pinned() && child.verify_running_main(&desktop).is_ok();
            if !child.wait_main_input()? {
                child.close_main_carrier();
                return child.wait();
            }
            let permitted = child.accept_native_restart(&current, || epoch(&source))?;
            let status = child.wait_for_portable_exit()?;
            // No numeric status alone or retries after a failed spawn.
            if !pinned()
                || !portable::Intent::Restart.apply(status, &mut Vec::new())
                || epoch(&source).as_ref() != Some(&permitted)
            {
                return Err(refused());
            }
            successor = Some(permitted);
        }
    })
}
