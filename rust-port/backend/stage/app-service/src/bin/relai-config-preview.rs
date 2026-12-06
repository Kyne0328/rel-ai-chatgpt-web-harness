use std::{env, error::Error, fs, path::PathBuf, process::ExitCode};
fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let first = args.next().ok_or("Usage: relai-config-preview <input.json> | --read-state|--ensure-state <private-fixture-directory>")?;
    #[cfg(unix)]
    if first == "--read-state" || first == "--ensure-state" {
        let dir = args.next().ok_or("Specify a private fixture directory.")?;
        if args.next().is_some() {
            return Err("Unexpected argument".into());
        }
        let store = relai_rust::onboarding::Store::open(dir.as_ref())?;
        let value = store.fixture_config(first == "--ensure-state")?;
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    let config = PathBuf::from(first);
    if args.next().is_some() {
        return Err("Unexpected argument".into());
    }
    let home = env::home_dir().ok_or("Cannot determine home directory")?;
    let cwd = env::current_dir()?;
    let input = serde_json::from_slice(&fs::read(config)?)?;
    let output = relai_rust::config::normalize(&input, &home, &cwd)?;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
