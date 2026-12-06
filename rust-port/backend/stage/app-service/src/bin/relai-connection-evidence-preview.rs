#[cfg(unix)]
fn run() -> std::io::Result<()> {
    use std::{
        env,
        io::{self, Write},
    };
    let invalid = || io::Error::other("An explicit synthetic connection snapshot is required.");
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--synthetic-snapshot")) {
        return Err(invalid());
    }
    let root = args.next().ok_or_else(invalid)?;
    if args.next().is_some() {
        return Err(invalid());
    }
    let data = relai_rust::connection_evidence::project(root.as_ref())?;
    writeln!(io::stdout().lock(), "{data}")
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic connection evidence input refused.");
            ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The synthetic connection evidence fixture is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
