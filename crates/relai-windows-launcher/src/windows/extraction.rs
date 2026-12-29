//! A dedicated inner executable: compiled instead of the installer role.
//! The outer self-extractor only owns lifetime and cleanup. Neither its name,
//! environment, parent PID nor argv grants a Clipboard operation.
#[cfg(not(feature = "native-portable-main"))]
mod drain;
#[cfg(feature = "native-portable-main")]
pub(super) mod native;
mod observer;
use super::{
    BACKEND, BACKEND_DIR, BOOTSTRAP, ExpectedImage, PinnedImage, PinnedWindowsDirectory, process,
    profile_digest, refused, registry::same_ordinal,
};
use crate::portable::{self, ELECTRON};
pub(in crate::windows) use observer::Observer;
use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetCurrentProcess, GetProcessId, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
};

fn process_times(process: HANDLE) -> io::Result<(u64, u64)> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all buffers point to disjoint FILETIMEs, process is held.
    if unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(refused());
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok((ticks(creation), ticks(exit)))
}

fn created(process: HANDLE) -> io::Result<u64> {
    process_times(process).map(|times| times.0)
}

fn live_parent(child: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: child is either the current process or the held extractor.
    // Use only its process entry. Reject a PID reused after child creation.
    unsafe {
        let child_id = GetProcessId(child);
        if child_id == 0 || WaitForSingleObject(child, 0) != WAIT_TIMEOUT {
            return Err(refused());
        }
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(refused());
        }
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while found != 0 && entry.th32ProcessID != child_id {
            found = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
        if found == 0
            || entry.th32ParentProcessID == 0
            || entry.th32ParentProcessID == entry.th32ProcessID
        {
            return Err(refused());
        }
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            entry.th32ParentProcessID,
        );
        if raw.is_null() {
            return Err(refused());
        }
        let parent = OwnedHandle::from_raw_handle(raw);
        if created(raw)? > created(child)? || WaitForSingleObject(raw, 0) != WAIT_TIMEOUT {
            return Err(refused());
        }
        Ok(parent)
    }
}

fn extractor() -> io::Result<OwnedHandle> {
    let file = env::var_os("PORTABLE_EXECUTABLE_FILE").ok_or_else(refused)?;
    let dir = env::var_os("PORTABLE_EXECUTABLE_DIR").ok_or_else(refused)?;
    if !Path::new(&file).is_absolute()
        || Path::new(&file).parent() != Some(Path::new(&dir))
        || env::var_os("PORTABLE_EXECUTABLE_APP_FILENAME").is_none_or(|v| v.is_empty())
    {
        return Err(refused());
    }
    // SAFETY: never reopen any path provided by the environment.
    unsafe {
        let parent = live_parent(GetCurrentProcess())?;
        let raw = parent.as_raw_handle();
        let mut path = vec![0; 32768];
        let mut n = path.len() as u32;
        if QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut n) == 0
            || n == 0
            || n as usize >= path.len()
            || !same_ordinal(&file, &OsString::from_wide(&path[..n as usize]))
            || WaitForSingleObject(raw, 0) != WAIT_TIMEOUT
        {
            return Err(refused());
        }
        Ok(parent)
    }
}

fn no_updater(root: &Path) -> bool {
    root.join("resources/app-update.yml")
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

// Idle never retains a worker handle. Each new claim, native call and
// terminal request must reacquire the same sealed file in the held slot.
fn reopen_worker(
    path: &Path,
    expected: &ExpectedImage,
    original: super::image::FileKey,
) -> io::Result<PinnedImage> {
    let worker = PinnedImage::open(path, expected)?;
    if worker.identity()? != original {
        return Err(refused());
    }
    Ok(worker)
}

#[cfg(not(feature = "native-portable-main"))]
pub(crate) fn run(
    expected: &ExpectedImage,
    backend: &ExpectedImage,
    archive: &ExpectedImage,
) -> io::Result<u32> {
    let wrapper = extractor()?;
    let launcher = env::current_exe()?;
    if launcher.file_name() != Some(OsStr::new(BOOTSTRAP)) {
        return Err(refused());
    }
    let root = launcher.parent().ok_or_else(refused)?;
    let backend_dir = root.join(BACKEND_DIR);
    let process = process::owned_current_process()?;
    let profile = profile_digest()?;
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    // The extracted launcher, Electron, ASAR and their common ancestry
    // stay pinned even between generations. The worker is per-turn only.
    PinnedWindowsDirectory::with_named_directory(&backend_dir, || {
        let electron = PinnedImage::open(&root.join(ELECTRON), expected)?;
        let worker_path = backend_dir.join(BACKEND);
        let mut startup_worker = PinnedImage::open(&worker_path, backend)?;
        let worker_key = startup_worker.identity()?;
        let asar = PinnedImage::open(&root.join("resources/app.asar"), archive)?;
        let own = PinnedImage::own_launcher(&launcher)?;
        let mut observer = Observer::open(&wrapper);
        let pinned = || {
            // SAFETY: the original wrapper handle is held for this entire run.
            (unsafe { WaitForSingleObject(wrapper.as_raw_handle(), 0) } == WAIT_TIMEOUT)
                && no_updater(root)
                && electron.verify_named().is_ok()
                && asar.verify_named().is_ok()
                && own.reconcile(&process).is_ok()
                && profile_digest()
                    .as_ref()
                    .is_ok_and(|current| current == &profile)
        };
        loop {
            if !pinned() {
                return Err(refused());
            }
            let tail = portable::command_tail(&args).ok_or_else(refused)?;
            let child = process::Child::suspended_portable(&electron, root, &tail)?;
            child.verify_image(&electron)?;
            if !pinned() {
                return Err(refused());
            }
            let mut child = child.resume()?;
            let current = || pinned() && child.verify_running_main(&electron).is_ok();
            let mut next = None;
            let claimed = child
                .claim_main(Some(&profile), &|| {
                    current() && startup_worker.verify_named().is_ok()
                })
                .is_ok();
            drop(startup_worker);
            if claimed {
                let mut previous = None;
                while matches!(child.wait_main_input(), Ok(true)) {
                    let turn = (|| {
                        let worker = reopen_worker(&worker_path, backend, worker_key)?;
                        let valid = || current() && worker.verify_named().is_ok();
                        child.relay_main_clipboard(root, &worker, &valid, &mut previous, &mut next)
                    })();
                    let Ok(retired) = turn else {
                        next = None;
                        break;
                    };
                    // Only a typed, retired result crossed the worker pin.
                    // Keep every other extraction-lifetime pin in place.
                    if !retired.publish_after_unpin(&mut observer) {
                        break;
                    }
                }
            }
            // Do not release the extractor (or start another generation)
            // while a direct Electron helper still maps this exact image.
            // Even if duplicating the handle failed, first wait for Main.
            let main = child.retain_portable_main();
            let status = if next.is_some() {
                child.wait_for_portable_exit()?
            } else {
                child.close_main_carrier();
                child.wait()?
            };
            drain::after_main(&main?, &electron, std::time::Duration::from_secs(2))?;
            let Some(intent) = next else {
                // Lost carrier, ordinary quit or unproved actor: exact exit
                // only. A matching numeric status cannot authorize a restart.
                return Ok(status);
            };
            if !pinned() || !intent.apply(status, &mut args) {
                return Err(refused());
            }
            startup_worker = reopen_worker(&worker_path, backend, worker_key)?;
        }
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn idle_worker_slot_reopens_only_the_original_sealed_file() -> io::Result<()> {
        let root = env::temp_dir().join(format!("relai-portable-slot-{}", std::process::id()));
        fs::create_dir(&root)?;
        let file = root.join("inert.bin");
        let withheld = root.join("withheld.bin");
        let seal = ExpectedImage {
            version: "1",
            bytes: 128,
            sha256: "24da1b81d0b16df6428eee73c69fcb2a93c76bc6df706f0c6670fe6bfe800464",
        };
        PinnedWindowsDirectory::with_named_directory(&root, || -> io::Result<()> {
            fs::write(&file, [b'x'; 128])?;
            let claim = PinnedImage::open(&file, &seal)?;
            let key = claim.identity()?;
            assert!(fs::rename(&file, &withheld).is_err());
            drop(claim);
            fs::rename(&file, &withheld)?;
            assert!(reopen_worker(&file, &seal, key).is_err());
            fs::copy(&withheld, &file)?;
            // Correct digest at the right path but a different NTFS file.
            assert!(reopen_worker(&file, &seal, key).is_err());
            fs::remove_file(&file)?;
            fs::rename(&withheld, &file)?;
            fs::write(&file, [b'y'; 128])?;
            assert!(reopen_worker(&file, &seal, key).is_err());
            fs::write(&file, [b'x'; 128])?;
            let turn = reopen_worker(&file, &seal, key)?;
            assert!(fs::rename(&file, &withheld).is_err());
            drop(turn);
            fs::remove_file(&file)
        })??;
        fs::remove_dir(root)
    }
}
