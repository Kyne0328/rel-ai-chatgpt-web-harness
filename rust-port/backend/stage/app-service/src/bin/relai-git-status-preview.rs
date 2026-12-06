use relai_rust::git_observation::{self, Options, Porcelain};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn main() -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line?)?;
        if let Some(root) = input["root"].as_str() {
            let files = input["paths"].as_array().map(|parts| {
                parts
                    .iter()
                    .map(|part| part.as_str().unwrap_or_default().to_owned())
                    .collect::<Vec<_>>()
            });
            let options = Options {
                branch: input["branch"].as_bool(),
                version: if input["version"].as_u64() == Some(2) {
                    Porcelain::V2
                } else {
                    Porcelain::V1
                },
                paths: files.as_deref(),
                timeout_ms: input["timeoutMs"].as_u64(),
                max_output_bytes: input["maxOutputBytes"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok()),
            };
            let result = match git_observation::plan(root.as_ref(), options) {
                Ok(p) => {
                    json!({"args": p.args, "timeoutMs": p.timeout.as_millis(), "maxOutputBytes":p.max_output_bytes})
                }
                Err(e) => json!({"error":e.to_string()}),
            };
            writeln!(output, "{result}")?;
            continue;
        }
        let result = match relai_rust::git_status::parse(input.as_str().unwrap_or_default()) {
            Ok(parsed) => {
                let paths: Vec<_> = parsed
                    .entries
                    .iter()
                    .map(|entry| entry.affected_paths())
                    .collect();
                json!({"parsed":parsed.as_json(),"formatted":parsed.format_lines(),"map":parsed.mutation_map(),"paths":paths})
            }
            Err(message) => json!({"error":message}),
        };
        writeln!(output, "{result}")?;
    }
    Ok(())
}
