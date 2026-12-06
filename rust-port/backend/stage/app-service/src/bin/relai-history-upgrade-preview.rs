//! Offline fixtures only. There is no profile discovery or in-place target path.
#[cfg(unix)]
fn main() {
    use relai_rust::history_upgrade::upgrade_closed_snapshot;
    let mut args = std::env::args_os().skip(1);
    let root = args.next().map(std::path::PathBuf::from);
    let option = args.next();
    let recover = option.as_deref() == Some(std::ffi::OsStr::new("--recover-from-backup"));
    let Some(path) = root.filter(|_| (option.is_none() || recover) && args.next().is_none()) else {
        eprintln!(
            "Usage: relai-history-upgrade-preview ABSOLUTE_PRIVATE_FIXTURE_DIR [--recover-from-backup]"
        );
        std::process::exit(2);
    };
    match upgrade_closed_snapshot(&path, recover) {
        Ok(recovered) => println!(
            "{}",
            serde_json::json!({"ok":true,"recovered":recovered,"schema":2,"extension":6})
        ),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
#[cfg(not(unix))]
fn main() {
    eprintln!("Offline upgrade preview requires Unix.");
    std::process::exit(2);
}
