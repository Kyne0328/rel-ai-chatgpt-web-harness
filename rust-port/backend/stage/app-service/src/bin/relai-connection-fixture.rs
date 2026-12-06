#[cfg(unix)]
fn run() -> std::io::Result<()> {
    use relai_rust::{connection_fixture as fixture, onboarding::Store};
    use std::{
        env,
        io::{self, Write},
    };
    let bad = || {
        io::Error::other(
            "Usage: relai-connection-fixture <private-directory> init-local [port] | init-relink-prepared [port] | status | prepare-relink | prepare-local | restore-backup",
        )
    };
    let mut argv = env::args_os().skip(1);
    let dir = argv.next().ok_or_else(bad)?;
    let action = argv.next().ok_or_else(bad)?;
    let action = action.to_str().ok_or_else(bad)?;
    let arg = argv.next();
    let initialize = matches!(action, "init-local" | "init-relink-prepared");
    if argv.next().is_some() || !initialize && arg.is_some() {
        return Err(bad());
    }
    let store = Store::open(dir.as_ref())?;
    let result = match action {
        "init-local" | "init-relink-prepared" => {
            let port = match arg {
                None => 3333,
                Some(v) => v
                    .to_str()
                    .and_then(|s| s.parse::<u16>().ok())
                    .ok_or_else(|| io::Error::other("Invalid local port."))?,
            };
            let local = fixture::init_local(&store, port)?;
            if action == "init-relink-prepared" {
                // Same two gated durable actions as separate legacy invocations.
                // No intermediate receipt or claim of multi-file atomicity.
                fixture::prepare(&store, fixture::Prepare::Relink)
            } else {
                Ok(local)
            }
        }
        "status" => fixture::status(&store),
        "prepare-relink" => fixture::prepare(&store, fixture::Prepare::Relink),
        "prepare-local" => fixture::prepare(&store, fixture::Prepare::LocalOnly),
        "restore-backup" => fixture::restore_backup(&store),
        _ => return Err(bad()),
    }?;
    writeln!(io::stdout().lock(), "{result}")
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        // Don't print fixture file paths, key material or arbitrary errors.
        Err(_) => {
            eprintln!("Synthetic connection fixture operation refused or incomplete.");
            ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The synthetic connection fixture is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
