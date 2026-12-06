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
            "Explicit synthetic startup stdin is required.",
        ));
    }
    let mut raw = Vec::new();
    io::stdin().lock().take(32769).read_to_end(&mut raw)?;
    if raw.len() > 32768 {
        return Err(io::Error::other("Startup fixture is oversized."));
    }
    let input = serde_json::from_slice(&raw)?;
    let dto = relai_rust::desktop_startup_preview::evaluate(&input).map_err(io::Error::other)?;
    writeln!(io::stdout().lock(), "{dto}")
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic desktop startup projection refused.");
            ExitCode::FAILURE
        }
    }
}
