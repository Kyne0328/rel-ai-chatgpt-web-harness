#[cfg(unix)]
#[path = "../history_preflight.rs"]
mod history_preflight;

#[cfg(unix)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    if let (Some(root), None) = (args.next(), args.next()) {
        match history_preflight::preflight(std::path::Path::new(&root)) {
            Ok(value) => {
                println!("{value}");
                return;
            }
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
    }
    eprintln!("Usage: relai-history-preflight PRIVATE_FIXTURE_DIR");
    std::process::exit(2);
}
#[cfg(not(unix))]
fn main() {
    eprintln!("Offline history preflight requires Unix.");
    std::process::exit(2);
}
