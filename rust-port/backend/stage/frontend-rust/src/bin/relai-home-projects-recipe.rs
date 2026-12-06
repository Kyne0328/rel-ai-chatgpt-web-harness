//! Build-time stdout only. No service, account, profile, or project access.
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().len() != 1 {
        return ExitCode::FAILURE;
    }
    println!("{}", relai_frontend::home_projects::recipe());
    ExitCode::SUCCESS
}
