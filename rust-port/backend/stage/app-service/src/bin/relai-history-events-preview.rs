use relai_rust::history_events::{Cursor, HistoryReader};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = std::env::args_os()
        .nth(1)
        .ok_or("Specify a closed offline fixture database.")?;
    let reader = HistoryReader::open_snapshot(Path::new(&snapshot))?;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let q: Value = serde_json::from_str(&line?)?;
        if q["kind"] == "activity" {
            let result = reader.activity_page(
                q["workspace"].as_str().unwrap_or_default(),
                q["principalFingerprint"].as_str().unwrap_or_default(),
                q["taskId"].as_str(),
                q["limit"].as_u64().unwrap_or(0).min(100) as usize,
                q["cursor"].as_str(),
                q["maxResponseBytes"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok()),
            );
            writeln!(
                out,
                "{}",
                result.unwrap_or_else(|e| json!({"error":e.to_string()}))
            )?;
            continue;
        }
        if q["kind"] == "tasks" {
            let result = reader.task_page(
                q["workspace"].as_str().unwrap_or_default(),
                q["principalFingerprint"].as_str().unwrap_or_default(),
                q["limit"].as_u64().unwrap_or(0).min(100) as usize,
                q["cursor"].as_str(),
                q["maxResponseBytes"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok()),
            );
            writeln!(
                out,
                "{}",
                result.unwrap_or_else(|e| json!({"error":e.to_string()}))
            )?;
            continue;
        }
        let result = q
            .get("cursor")
            .filter(|v| !v.is_null())
            .map(Cursor::parse)
            .transpose()
            .and_then(|cursor| {
                reader.page(
                    q["workspace"].as_str().unwrap_or_default(),
                    q["principalFingerprint"].as_str().unwrap_or_default(),
                    q["taskId"].as_str(),
                    q["limit"].as_u64().unwrap_or(0).min(500) as usize,
                    cursor.as_ref(),
                )
            });
        writeln!(
            out,
            "{}",
            match result {
                Ok(value) => value,
                Err(error) => json!({"error":error.to_string()}),
            }
        )?;
    }
    Ok(())
}
