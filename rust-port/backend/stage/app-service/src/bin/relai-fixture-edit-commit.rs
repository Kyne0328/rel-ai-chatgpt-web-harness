//! Opt-in write-path check. Only writes to a unique private directory created by this process.
//! Never accepts a path, existing workspace, symlink, command, or replacement target from the caller.
#[cfg(unix)]
fn run() -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use relai_rust::edit_plan;
    use serde_json::json;
    use std::{
        fs::{self, OpenOptions},
        io::{self, Read, Write},
        os::unix::fs::OpenOptionsExt,
    };
    const MAX_REQUEST: u64 = 4 * 1024 * 1024;
    if std::env::args_os().nth(1).as_deref()
        != Some(std::ffi::OsStr::new("--apply-to-temp-fixture"))
        || std::env::args_os().nth(2).is_some()
    {
        return Err("Explicit --apply-to-temp-fixture is required.".into());
    }
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_REQUEST + 1)
        .read_to_end(&mut input)?;
    if input.len() as u64 > MAX_REQUEST {
        return Err("Replacement request too large.".into());
    }
    let request: serde_json::Value = serde_json::from_slice(&input)?;
    let (mut receipt, next) = edit_plan::plan(&request)?;
    let original = request["content"]
        .as_str()
        .ok_or("Missing fixture content.")?;
    let dir = tempfile::Builder::new()
        .prefix("relai-edit-commit-")
        .tempdir_in("/tmp")?;
    let base = dir.path();
    let current = base.join("fixture.txt");
    let staged = base.join(".replacement");
    let create = |path: &std::path::Path, value: &str| -> io::Result<()> {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        out.write_all(value.as_bytes())?;
        out.sync_all()
    };
    create(&current, original)?;
    let changed = receipt["changed"]
        .as_bool()
        .ok_or("Invalid plan changed flag.")?;
    if changed {
        create(&staged, &next)?;
        if fs::read(&current)? != original.as_bytes() {
            return Err("Fixture changed before commit.".into());
        }
        fs::rename(&staged, &current)?;
        fs::File::open(base)?.sync_all()?;
    }
    if fs::read(&current)? != next.as_bytes() {
        return Err("Committed fixture content differs.".into());
    }
    dir.close()?;
    receipt["dryRun"] = json!(false);
    receipt["mutationEffect"] = json!(if changed { "applied" } else { "none" });
    receipt["changedFiles"] = json!(if changed { vec!["fixture.txt"] } else { vec![] });
    if changed {
        receipt["verified"] = json!(true);
        receipt["bytes"] = json!(next.len());
    }
    Ok(receipt)
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(receipt) => {
            println!("{receipt}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("Fixture-only commit requires Unix.");
    std::process::ExitCode::FAILURE
}
