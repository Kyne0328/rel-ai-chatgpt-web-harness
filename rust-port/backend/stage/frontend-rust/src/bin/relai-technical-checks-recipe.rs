//! Build-time stdout only. No runtime checks, tool grants or profile reads.
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().len() != 1 {
        return ExitCode::FAILURE;
    }
    println!("{}", relai_frontend::technical_checks::recipe());
    ExitCode::SUCCESS
}
