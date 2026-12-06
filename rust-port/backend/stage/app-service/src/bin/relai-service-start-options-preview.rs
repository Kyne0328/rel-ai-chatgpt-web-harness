use std::{
    env,
    ffi::OsStr,
    io::{self, Read, Write},
    process::ExitCode,
};

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new("--synthetic-stdin")) || args.next().is_some() {
        return Err(io::Error::other("Explicit synthetic stdin required."));
    }
    let mut raw = Vec::new();
    io::stdin().lock().take(8193).read_to_end(&mut raw)?;
    if raw.len() > 8192 {
        return Err(io::Error::other("Synthetic startup options are oversized."));
    }
    let input = serde_json::from_slice(&raw)?;
    let result =
        relai_rust::service_start_options_preview::project(&input).map_err(io::Error::other)?;
    writeln!(io::stdout().lock(), "{result}")
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic service start options refused.");
            ExitCode::FAILURE
        }
    }
}
