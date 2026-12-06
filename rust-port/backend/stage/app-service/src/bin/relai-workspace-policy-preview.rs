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
            "Explicit synthetic stdin mode is required.",
        ));
    }
    let mut data = Vec::new();
    io::stdin()
        .lock()
        .take(64 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 64 * 1024 {
        return Err(io::Error::other("Fixture input is oversized."));
    }
    let value = serde_json::from_slice(&data)?;
    writeln!(
        io::stdout().lock(),
        "{}",
        relai_rust::workspace_policy_preview::evaluate(&value)
    )
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic workspace policy input refused.");
            ExitCode::FAILURE
        }
    }
}
