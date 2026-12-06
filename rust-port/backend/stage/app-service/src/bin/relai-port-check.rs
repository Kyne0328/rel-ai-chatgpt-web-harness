use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("workspace-root") {
        eprintln!("Usage: relai-port-check workspace-root <absolute-path> [label]");
        return ExitCode::from(2);
    }
    let Some(path) = args.next() else {
        eprintln!("Missing path.");
        return ExitCode::from(2);
    };
    let label = args.next().unwrap_or_else(|| "Workspace path".into());
    if args.next().is_some() {
        eprintln!("Too many arguments.");
        return ExitCode::from(2);
    }
    match relai_rust::workspace_root(&path, &label) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
