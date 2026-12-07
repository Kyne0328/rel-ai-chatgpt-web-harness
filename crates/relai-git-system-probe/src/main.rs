//! Private installed transport for the fixed desktop diagnostic, not an MCP tool.
use std::process::ExitCode;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn main() -> ExitCode {
    use std::{env, io, io::Write};

    // There is no IPC payload, command line option, or stdin protocol.
    if env::args_os().nth(1).is_some() || !stdin_is_dev_null() {
        return ExitCode::from(64);
    }
    let Some(mut version) = relai_git_system_probe::probe_system_git_version() else {
        return ExitCode::from(69);
    };
    version.push('\n');
    if io::stdout().lock().write_all(version.as_bytes()).is_err() {
        return ExitCode::from(74);
    }
    ExitCode::SUCCESS
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn stdin_is_dev_null() -> bool {
    use std::{
        fs::{self, File},
        io,
        os::{
            fd::AsFd,
            unix::fs::{FileTypeExt, MetadataExt},
        },
    };

    let observed = io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| File::from(fd).metadata());
    let (Ok(observed), Ok(null)) = (observed, fs::metadata("/dev/null")) else {
        return false;
    };
    observed.file_type().is_char_device()
        && null.file_type().is_char_device()
        && (observed.dev(), observed.ino(), observed.rdev())
            == (null.dev(), null.ino(), null.rdev())
}

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
fn main() -> ExitCode {
    ExitCode::from(69)
}
