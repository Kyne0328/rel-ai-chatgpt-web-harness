//! Inspection only. This stdin fixture has no filesystem, process, signing,
//! tool registration, runtime state access, or validate-and-run capability.
use relai_rust::validation_plan::{MAX_FRAME, preview};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Validation preview only accepts newline-delimited fixture JSON on stdin.");
        std::process::exit(2);
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut frame = Vec::new();
        let count = (&mut input)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut frame)?;
        if count == 0 {
            return Ok(());
        }
        if count > MAX_FRAME {
            writeln!(
                output,
                "{}",
                json!({"ok":false,"error":"Validation preview frame exceeds 512 KiB."})
            )?;
            output.flush()?;
            return Ok(());
        }
        let response = match serde_json::from_slice::<Value>(&frame) {
            Ok(value) => match preview(&value) {
                Ok(result) => result,
                Err(error) => json!({"ok":false,"error":error}),
            },
            Err(_) => json!({"ok":false,"error":"Invalid validation preview JSON."}),
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
}
