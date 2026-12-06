use std::{
    env,
    io::{self, Read, Write},
    process::ExitCode,
};
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--synthetic-stdin"))
        || args.next().is_some()
    {
        return Err(io::Error::other(
            "Explicit synthetic runtime stdin is required.",
        ));
    }
    let mut raw = Vec::new();
    io::stdin().lock().take(65537).read_to_end(&mut raw)?;
    if raw.len() > 65536 {
        return Err(io::Error::other("Fixture trace is oversized."));
    }
    let input = serde_json::from_slice(&raw)?;
    let result = relai_rust::desktop_runtime_replay::replay(&input).map_err(io::Error::other)?;
    writeln!(io::stdout().lock(), "{result}")
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic desktop runtime receipt sequence refused.");
            ExitCode::FAILURE
        }
    }
}
