#[cfg(unix)]
fn main() -> std::io::Result<()> {
    use relai_rust::onboarding::{Store, status};
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};

    let root = std::env::args_os()
        .nth(1)
        .ok_or_else(|| std::io::Error::other("Specify a private fixture directory."))?;
    let store = Store::open(root.as_ref())?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let q: Value = serde_json::from_str(&line?)?;
        let answer = match q["action"].as_str() {
            Some("read" | "status") => store.read(q["restore"] == true).map(|data| {
                if q["action"] == "status" {
                    status(data.as_ref())
                } else {
                    json!(data)
                }
            }),
            Some("desktop-handoff") => store.desktop_handoff(),
            Some("dashboard-complete") => store.finish_setup(&q["data"]),
            Some("setup-status") => store.existing_setup_status(),
            Some("write") => store.write(&q["data"]).map(|_| json!(true)),
            _ => Err(std::io::Error::other("Unknown fixture action.")),
        };
        writeln!(
            out,
            "{}",
            match answer {
                Ok(data) => json!({"data":data}),
                Err(error) => json!({"error":error.to_string()}),
            }
        )?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("Onboarding fixture preview is not yet supported on this platform.");
    std::process::ExitCode::FAILURE
}
