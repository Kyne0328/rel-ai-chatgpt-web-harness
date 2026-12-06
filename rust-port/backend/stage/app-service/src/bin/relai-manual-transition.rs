//! Canonical state transition fixture. Does not load or mutate an existing task.
use relai_rust::manual_task;
use std::io::{self, BufRead, Read, Write};
fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).is_some() {
        std::process::exit(2);
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut frame = Vec::new();
    loop {
        frame.clear();
        if (&mut input).take(4097).read_until(b'\n', &mut frame)? == 0 {
            break;
        }
        if frame.len() > 4096 {
            writeln!(
                output,
                "{}",
                serde_json::json!({"ok":false,"code":"INVALID_TASK_INPUT"})
            )?;
            break;
        }
        let result = serde_json::from_slice(&frame)
            .map(|frame: serde_json::Value| {
                if frame.get("action").is_some() {
                    manual_task::complete_plan(&frame)
                } else {
                    manual_task::check(&frame)
                }
            })
            .unwrap_or_else(|_| serde_json::json!({"ok":false,"code":"INVALID_TASK_INPUT"}));
        writeln!(output, "{result}")?;
    }
    Ok(())
}
