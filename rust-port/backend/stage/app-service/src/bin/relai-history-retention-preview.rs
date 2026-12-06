#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use relai_rust::history_retention::{RetentionWindow, plan};
    use std::path::Path;
    let a = std::env::args().skip(1).collect::<Vec<_>>();
    if !(2..=4).contains(&a.len()) {
        return Err("Usage: relai-history-retention-preview PRIVATE_CLOSED_SNAPSHOT NOW_MS [DAYS [BUDGET_BYTES]]".into());
    }
    let cfg = RetentionWindow {
        now_ms: a[1].parse()?,
        days: a.get(2).map(|v| v.parse()).transpose()?.unwrap_or(180),
        budget_bytes: a
            .get(3)
            .map(|v| v.parse())
            .transpose()?
            .unwrap_or(1024 * 1024 * 1024),
    };
    match plan(Path::new(&a[0]), &cfg) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    Ok(())
}
#[cfg(not(unix))]
fn main() {
    eprintln!("Offline retention preview requires Unix.");
    std::process::exit(2);
}
