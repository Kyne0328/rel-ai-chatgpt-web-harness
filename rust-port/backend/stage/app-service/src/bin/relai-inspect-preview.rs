//! Offline synthetic text preview; no paths are accepted.
use relai_rust::inspect_preview::{MAX_FRAME, preview};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Expected newline-delimited JSON with synthetic Rust source on stdin.");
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
                json!({"ok":false,"error":"Rust preview frame exceeds 128 KiB."})
            )?;
            return output.flush();
        }
        let response = match serde_json::from_slice::<Value>(&frame) {
            Ok(value) => match preview(&value) {
                Ok(value) => value,
                Err(error) => json!({"ok":false,"error":error}),
            },
            Err(_) => json!({"ok":false,"error":"Invalid Rust preview JSON."}),
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
}
