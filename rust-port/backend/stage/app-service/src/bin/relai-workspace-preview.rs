use std::{
    env,
    io::{self, BufRead, Write},
    path::PathBuf,
};
fn main() -> io::Result<()> {
    let home = env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let cwd = env::current_dir()?;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let input: serde_json::Value = serde_json::from_str(&line?)?;
        let error = |e: serde_json::Value| serde_json::json!({"error": e});
        let result = match relai_rust::config::normalize(&input["config"], &home, &cwd) {
            Ok(config) => match relai_rust::workspace::resolve(
                &config,
                input["input"].as_str().unwrap_or_default(),
            ) {
                Ok(workspace) => workspace.as_json(),
                Err(e) => error(e.as_json()),
            },
            Err(message) => error(serde_json::json!({"message":message})),
        };
        writeln!(out, "{result}")?;
    }
    Ok(())
}
