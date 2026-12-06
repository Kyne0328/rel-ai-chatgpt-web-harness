//! Bounded one-request CLI for a selected work session in a closed fixture.
#[cfg(unix)]
fn run() -> Result<serde_json::Value, &'static str> {
    use relai_rust::history_session::preview;
    use std::{
        io::{self, Read},
        path::Path,
    };
    const BAD: &str = "invalid_history_session_request";
    let mut args = std::env::args_os().skip(1);
    let (Some(root), None) = (args.next(), args.next()) else {
        return Err(BAD);
    };
    let mut frame = Vec::new();
    io::stdin()
        .lock()
        .take(4097)
        .read_to_end(&mut frame)
        .map_err(|_| BAD)?;
    let request = frame
        .strip_suffix(b"\n")
        .filter(|line| frame.len() <= 4096 && !line.contains(&b'\n'))
        .ok_or(BAD)?;
    let value = serde_json::from_slice(request).map_err(|_| BAD)?;
    preview(Path::new(&root), &value)
}

#[cfg(unix)]
fn main() {
    match run() {
        Ok(result) => println!("{result}"),
        Err(reason) => {
            eprintln!("{reason}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("closed_history_snapshot_required");
    std::process::exit(2);
}
