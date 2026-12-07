//! Shared owner-operated read-only configuration Doctor command.
use std::{ffi::OsString, io::Write, process::ExitCode};

use crate::config_doctor_args as args;

const USAGE: &str = "Usage: relai-mcp-config doctor [workspace-path]";

/// Render the existing read-only Doctor check or help without changing configuration.
pub fn run(arguments: &[OsString]) -> ExitCode {
    use relai_config_domain::ConfigLocation;
    match args::doctor(arguments) {
        args::Doctor::Help => {
            println!(
                "{USAGE}\n\nCheck local configuration and configured directory metadata.\nThe optional workspace path is ignored in read-only mode.\nExit codes: 0 when no health error is reported, 2 for a health error, 1 for a command error.\n--fix is not available."
            );
            return ExitCode::SUCCESS;
        }
        args::Doctor::FixRefused => {
            eprintln!("This command only checks health. --fix is not available.");
            return ExitCode::FAILURE;
        }
        args::Doctor::Invalid => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
        args::Doctor::Check => {}
    }
    let report = match ConfigLocation::from_process().and_then(|config| config.doctor()) {
        Ok(report) => report,
        Err(_) => {
            // Neither config path nor parser/OS values belong in this report.
            eprintln!("The primary Rel.AI configuration could not be checked.");
            return ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    if serde_json::to_writer_pretty(&mut out, &report).is_err()
        || out.write_all(b"\n").and_then(|()| out.flush()).is_err()
    {
        return ExitCode::FAILURE;
    }
    if report["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
