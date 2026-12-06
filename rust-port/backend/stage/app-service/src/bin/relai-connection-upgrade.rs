#[cfg(unix)]
fn run() -> std::io::Result<()> {
    use relai_rust::{connection_upgrade as upgrade, onboarding::Store};
    use std::{
        env,
        io::{self, Write},
    };
    let bad = || {
        io::Error::other(
            "Usage: relai-connection-upgrade plan <marked-1.3.0-fixture> | apply <marked-1.3.0-fixture> <new-private-fixture>",
        )
    };
    let mut args = env::args_os().skip(1);
    let op = args.next().ok_or_else(bad)?;
    let source = Store::open(args.next().ok_or_else(bad)?.as_ref())?;
    let receipt = match op.to_str() {
        Some("plan") if args.next().is_none() => upgrade::preview(&source)?,
        Some("apply") => {
            let dest = args.next().ok_or_else(bad)?;
            if args.next().is_some() {
                return Err(bad());
            }
            upgrade::apply(&source, &Store::open(dest.as_ref())?)?
        }
        _ => return Err(bad()),
    };
    writeln!(io::stdout().lock(), "{receipt}")
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!(
                "Synthetic legacy copy refused or incomplete; no settings were written to the source."
            );
            ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The synthetic connection upgrade fixture is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
