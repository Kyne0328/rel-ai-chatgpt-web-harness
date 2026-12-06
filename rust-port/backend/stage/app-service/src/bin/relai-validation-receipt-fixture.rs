//! A pure, named receipt fixture, not a tool runner or validation authority.
use relai_rust::validation_receipt::{Case, preview};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let case = args
        .next()
        .and_then(|arg| arg.to_str().and_then(Case::named));
    let (Some(case), None) = (case, args.next()) else {
        eprintln!("Expected one fixed validation receipt fixture name.");
        return ExitCode::from(2);
    };
    match preview(case) {
        Ok(receipt) => {
            println!("{receipt}");
            ExitCode::SUCCESS
        }
        Err(_) => {
            eprintln!("Fixed validation evidence could not be projected.");
            ExitCode::FAILURE
        }
    }
}
