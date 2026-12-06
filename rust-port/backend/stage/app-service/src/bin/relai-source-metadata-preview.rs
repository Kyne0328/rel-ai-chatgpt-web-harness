//! Bounded source metadata fixture, not a language parser or a file reader.
use relai_rust::source_metadata_preview::{MAX_FRAME, preview};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Expected newline-delimited logical metadata on stdin.");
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
                json!({"ok":false,"error":"Metadata fixture frame exceeds 64 KiB."})
            )?;
            return output.flush();
        }
        let response = match serde_json::from_slice::<Value>(&frame) {
            Ok(value) => match preview(&value) {
                Ok(output) => output,
                Err(error) => json!({"ok":false,"error":error}),
            },
            Err(_) => json!({"ok":false,"error":"Invalid metadata fixture JSON."}),
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
}
