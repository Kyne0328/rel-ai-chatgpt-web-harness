#[cfg(unix)]
fn run() -> std::io::Result<()> {
    use relai_rust::{onboarding::Store, workspace_registry as registry};
    use std::{
        env,
        io::{self, Read, Write},
    };
    let bad = || {
        io::Error::other(
            "Usage: relai-workspace-registry <private-directory> init|bootstrap|list|edit (edit reads a JSON object from stdin)",
        )
    };
    let mut args = env::args_os().skip(1);
    let root = args.next().ok_or_else(bad)?;
    let command = args.next().ok_or_else(bad)?;
    if args.next().is_some() {
        return Err(bad());
    }
    let store = Store::open(root.as_ref())?;
    let result = match command.to_str() {
        Some("init") => registry::init(&store)?,
        Some("bootstrap") => registry::bootstrap(&store)?,
        Some("list") => registry::list(&store)?,
        Some("edit") => {
            let mut data = Vec::new();
            io::stdin().lock().take(65537).read_to_end(&mut data)?;
            if data.len() > 65536 {
                return Err(bad());
            }
            registry::edit(&store, &serde_json::from_slice(&data)?)?
        }
        _ => return Err(bad()),
    };
    writeln!(io::stdout().lock(), "{result}")
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Synthetic workspace registry operation refused or incomplete.");
            ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The synthetic workspace registry is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
