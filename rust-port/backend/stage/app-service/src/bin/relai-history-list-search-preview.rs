//! One literal query for one known loaded task page in a closed owned fixture.
#[cfg(unix)]
fn run() -> Result<serde_json::Value, &'static str> {
    use relai_rust::history_list_search::preview;
    use std::{
        io::{self, Read},
        path::Path,
    };
    const BAD: &str = "invalid_history_list_search_request";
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
    let line = frame
        .strip_suffix(b"\n")
        .filter(|line| frame.len() <= 4096 && !line.contains(&b'\n'))
        .ok_or(BAD)?;
    let input = serde_json::from_slice(line).map_err(|_| BAD)?;
    preview(Path::new(&root), &input)
}

#[cfg(unix)]
fn main() {
    match run() {
        Ok(value) => println!("{value}"),
        Err(code) => {
            eprintln!("{code}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("closed_history_snapshot_required");
    std::process::exit(2);
}
