//! Build-time stdout only. It owns no settings or runtime endpoint.
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().len() != 1 {
        return ExitCode::FAILURE;
    }
    println!("{}", relai_frontend::appearance::recipe());
    ExitCode::SUCCESS
}
