//! Single bounded JSON input. Reports a dry-run receipt, never any file content or filesystem effects.
use relai_rust::edit_plan;
use std::{
    io::{self, Read},
    process::ExitCode,
};
const MAX_REQUEST: u64 = 4 * 1024 * 1024;
fn build_receipt() -> Result<serde_json::Value, &'static str> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_REQUEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read input.")?;
    if bytes.len() as u64 > MAX_REQUEST {
        return Err("Replacement request too large.");
    }
    let input = serde_json::from_slice(&bytes).map_err(|_| "Invalid JSON request.")?;
    edit_plan::plan(&input).map(|(receipt, _)| receipt)
}
fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Supply a replacement plan on standard input only.");
        return ExitCode::FAILURE;
    }
    match build_receipt() {
        Ok(receipt) => {
            println!("{receipt}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
