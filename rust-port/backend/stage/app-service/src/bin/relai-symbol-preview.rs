//! A one-shot bounded, inline Rust fixture lookup. No path arguments.
use relai_rust::symbol_preview::{MAX_FRAME, preview};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Only newline-delimited symbol fixtures are accepted on stdin.");
        std::process::exit(2);
    }
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    loop {
        let mut frame = Vec::new();
        let size = (&mut stdin)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut frame)?;
        if size == 0 {
            return Ok(());
        }
        if size > MAX_FRAME {
            writeln!(
                stdout,
                "{}",
                json!({"ok":false,"error":"Symbol fixture frame exceeds 128 KiB."})
            )?;
            return stdout.flush();
        }
        let result = match serde_json::from_slice::<Value>(&frame) {
            Ok(input) => match preview(&input) {
                Ok(value) => value,
                Err(msg) => json!({"ok":false,"error":msg}),
            },
            Err(_) => json!({"ok":false,"error":"Invalid symbol fixture JSON."}),
        };
        writeln!(stdout, "{result}")?;
        stdout.flush()?;
    }
}
