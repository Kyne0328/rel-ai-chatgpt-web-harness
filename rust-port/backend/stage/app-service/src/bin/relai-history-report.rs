//! Operator-only preview; it reads only the fixed output of the offline fixture upgrader.
#[cfg(unix)]
fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
#[cfg(unix)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use relai_rust::{history_report::report, history_retention::RetentionWindow};
    use std::path::Path;
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if !(4..=6).contains(&args.len()) {
        return Err("Usage: relai-history-report PRIVATE_FIXTURE_DIR WORKSPACE PRINCIPAL_FINGERPRINT NOW_MS [DAYS [BUDGET_BYTES]]".into());
    }
    let cfg = RetentionWindow {
        now_ms: args[3].parse()?,
        days: args.get(4).map(|s| s.parse()).transpose()?.unwrap_or(180),
        budget_bytes: args
            .get(5)
            .map(|s| s.parse())
            .transpose()?
            .unwrap_or(1024 * 1024 * 1024),
    };
    let result = report(Path::new(&args[0]), &args[1], &args[2], &cfg)?;
    println!("{result}");
    Ok(())
}
#[cfg(not(unix))]
fn main() {
    eprintln!("Offline history report requires Unix.");
    std::process::exit(2);
}
