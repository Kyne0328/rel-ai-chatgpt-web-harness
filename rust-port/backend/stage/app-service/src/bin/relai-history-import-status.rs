//! Inspect only the release's recorded legacy-import status on a sealed fixture.
#[cfg(unix)]
fn main() {
    use std::path::Path;
    const INVALID: &str = "explicit_history_import_snapshot_required";
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (Some(root), None) => relai_rust::history_import_status::import_status(Path::new(&root)),
        _ => Err(INVALID),
    };
    match result {
        Ok(receipt) => println!("{receipt}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("history_import_snapshot_unavailable");
    std::process::exit(1);
}
