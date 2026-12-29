//! The extractor's one cleanup pass follows ExecWait. Electron Main may
//! exit before its last same-image helper. Do not transfer any authority:
//! the only operation on a reconciled helper is a bounded signal wait.
use super::{PinnedImage, created, process_times, refused, same_ordinal};
use crate::windows::image::ReconcileFailure;
use std::{
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
};

// Snapshot names and PIDs are only hints. Never open a reported path, read
// command lines or follow grandchildren. Main has already signalled exit.
fn direct(main: u32, name: &OsStr) -> io::Result<Vec<u32>> {
    let mut ids = Vec::new();
    // SAFETY: hold one snapshot and provide a correctly sized entry throughout.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(refused());
        }
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut row = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot.as_raw_handle(), &mut row);
        while more != 0 {
            if row.th32ParentProcessID == main
                && row.th32ProcessID != main
                && row.th32ProcessID != 0
            {
                let end = row
                    .szExeFile
                    .iter()
                    .position(|&v| v == 0)
                    .ok_or_else(refused)?;
                if same_ordinal(&OsString::from_wide(&row.szExeFile[..end]), name) {
                    ids.push(row.th32ProcessID);
                }
            }
            more = Process32NextW(snapshot.as_raw_handle(), &mut row);
        }
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(refused());
        }
    }
    Ok(ids)
}

fn remaining_helpers(main: &OwnedHandle, image: &PinnedImage) -> io::Result<Vec<OwnedHandle>> {
    let mut helpers = Vec::new();
    let raw = main.as_raw_handle();
    // SAFETY: original CreateProcess handle retained across the exact exit.
    let id = unsafe { GetProcessId(raw) };
    if id == 0 || unsafe { WaitForSingleObject(raw, 0) } != WAIT_OBJECT_0 {
        return Err(refused());
    }
    let (birth, exit) = process_times(raw)?;
    if birth == 0 || birth >= exit {
        return Err(refused());
    }
    let name = image.launch_path()?.file_name().ok_or_else(refused)?;
    let mut candidates = Vec::new();
    for pid in direct(id, name)? {
        // SAFETY: only non-inheritable query and synchronization rights.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        // SAFETY: retain each successful OpenProcess result through recheck.
        let held = (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) });
        candidates.push((pid, held));
    }
    if candidates.is_empty() {
        return Ok(helpers);
    }
    let confirmed = direct(id, name)?;
    for (pid, held) in candidates {
        let Some(helper) = held else {
            // A child can exit between enumeration and OpenProcess. Access
            // denied on a still-present candidate is not proof of retirement.
            if confirmed.contains(&pid) {
                return Err(refused());
            }
            continue;
        };
        let raw = helper.as_raw_handle();
        match unsafe { WaitForSingleObject(raw, 0) } {
            WAIT_OBJECT_0 => continue,
            WAIT_TIMEOUT => (),
            _ => return Err(refused()),
        }
        // A reused PID cannot establish descent. Check the strict lifetime
        // and confirm PPID again while both kernel objects are held.
        let born = created(raw)?;
        if unsafe { GetProcessId(raw) } != pid
            || !crate::portable::during_main(birth, born, exit)
            || !confirmed.contains(&pid)
        {
            if unsafe { WaitForSingleObject(raw, 0) } == WAIT_OBJECT_0 {
                continue;
            }
            return Err(refused());
        }
        match image.reconcile(&helper) {
            Ok(()) => (),
            Err(ReconcileFailure::NativeName) => continue,
            Err(_) if unsafe { WaitForSingleObject(raw, 0) } == WAIT_OBJECT_0 => continue,
            Err(error) => return Err(error.into_io()),
        }
        helpers.push(helper);
    }
    Ok(helpers)
}

pub(super) fn after_main(
    main: &OwnedHandle,
    image: &PinnedImage,
    budget: Duration,
) -> io::Result<()> {
    let start = Instant::now();
    let helpers = remaining_helpers(main, image)?;
    wait_for_helpers(&helpers, budget.saturating_sub(start.elapsed()))?;
    image.verify_named()
}

fn wait_for_helpers(helpers: &[OwnedHandle], budget: Duration) -> io::Result<()> {
    let start = Instant::now();
    for helper in helpers {
        let remaining = budget.saturating_sub(start.elapsed()).as_millis() as u32;
        // SAFETY: retained, generation-checked process; one shared deadline.
        if unsafe { WaitForSingleObject(helper.as_raw_handle(), remaining) } != WAIT_OBJECT_0 {
            return Err(refused());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        io::{BufRead, BufReader, Write},
        os::windows::io::AsHandle,
        process::{Command, Stdio},
    };

    // runProof captures libtest stdout; report only a fixed failed stage on
    // inherited stderr, never child output, process details or OS errors.
    fn failure(stage: &'static str) -> io::Error {
        let _ = writeln!(io::stderr().lock(), "RELAI_PORTABLE_DRAIN_FAILURE={stage}");
        refused()
    }

    fn pinned_fixture() -> io::Result<PinnedImage> {
        let path = env::current_exe().map_err(|_| failure("fixture-path"))?;
        PinnedImage::own_launcher(&path).map_err(|_| failure("fixture-pin"))
    }

    // Disposable three-process fixture in the Portable launcher test binary.
    // Only the test owner holds the pipe writer. Even a failed assertion
    // closes it and releases the helper without killing any process.
    fn fixture(image: &PinnedImage, name: &str) -> io::Result<Command> {
        // Cargo can start this test via an 8.3 TEMP alias. As in the real
        // launcher, use the normalized name of the pinned image for creation;
        // never relax the exact native-name comparison during reconciliation.
        let mut command = Command::new(image.launch_path().map_err(|_| failure("launch-path"))?);
        command.args([
            "--ignored",
            "--exact",
            &format!("{}::{name}", module_path!().split_once("::").unwrap().1),
        ]);
        Ok(command)
    }

    #[test]
    #[ignore = "launched only by the disposable Main fixture"]
    fn hold_mapping() -> io::Result<()> {
        io::stderr().write_all(b"ready\n")?;
        io::copy(&mut io::stdin(), &mut io::sink())?;
        Ok(())
    }

    #[test]
    #[ignore = "launched only by the Portable kernel regression"]
    fn exit_before_helper() -> io::Result<()> {
        let image = pinned_fixture()?;
        let mut child = fixture(&image, "hold_mapping")?
            .stdin(Stdio::inherit())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| failure("helper-spawn"))?;
        let output = BufReader::new(child.stderr.take().unwrap());
        if !output.lines().any(|line| line.is_ok_and(|s| s == "ready")) {
            return Err(failure("helper-ready"));
        }
        // Pin and reconcile the live helper before allowing Main to exit.
        // The outer owner must still discover it independently after exit.
        let helper = child
            .as_handle()
            .try_clone_to_owned()
            .map_err(|_| failure("helper-handle"))?;
        image
            .reconcile(&helper)
            .map_err(|_| failure("helper-image"))?;
        drop(child);
        Ok(())
    }

    #[test]
    #[ignore = "runs with the existing Windows Portable package proofs"]
    fn retire_after_main() -> io::Result<()> {
        let image = pinned_fixture()?;
        let mut main = fixture(&image, "exit_before_helper")?
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| failure("main-spawn"))?;
        let pin = main
            .as_handle()
            .try_clone_to_owned()
            .map_err(|_| failure("main-handle"))?;
        let writer = main.stdin.take().unwrap();
        // SAFETY: bounded fixture startup; on failure the writer drops.
        if unsafe { WaitForSingleObject(pin.as_raw_handle(), 10_000) } != WAIT_OBJECT_0 {
            return Err(failure("main-wait"));
        }
        if !main.wait().map_err(|_| failure("main-query"))?.success() {
            return Err(failure("main-status"));
        }
        let held = remaining_helpers(&pin, &image).map_err(|_| failure("helper-discovery"))?;
        if held.len() != 1 {
            return Err(failure("helper-count"));
        }
        if after_main(&pin, &image, Duration::ZERO).is_ok() {
            return Err(failure("early-retirement"));
        }
        // SAFETY: the exact process object is retained across both checks.
        let helper = held[0].as_raw_handle();
        if unsafe { WaitForSingleObject(helper, 0) } != WAIT_TIMEOUT {
            return Err(failure("helper-not-live"));
        }
        drop(writer);
        wait_for_helpers(&held, Duration::from_secs(2)).map_err(|_| failure("helper-wait"))?;
        // SAFETY: the same held helper must now be signalled.
        if unsafe { WaitForSingleObject(helper, 0) } != WAIT_OBJECT_0 {
            return Err(failure("helper-not-signalled"));
        }
        after_main(&pin, &image, Duration::ZERO).map_err(|_| failure("final-drain"))?;
        Ok(())
    }
}
