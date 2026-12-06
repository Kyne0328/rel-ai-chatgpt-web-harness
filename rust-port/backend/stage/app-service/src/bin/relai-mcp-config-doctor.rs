//! Opt-in read-only CLI role. Install as relai-mcp-config, not alongside the
//! standalone developer configuration-management binary.
use std::process::ExitCode;

#[cfg(unix)]
#[path = "support/config_doctor.rs"]
mod config_doctor;

#[cfg(unix)]
#[path = "support/installed_config_doctor_args.rs"]
mod installed_config_doctor_args;

#[cfg(unix)]
fn main() -> ExitCode {
    use installed_config_doctor_args::Command;
    const USAGE: &str = "Usage: relai-mcp-config doctor [workspace-path]";
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match installed_config_doctor_args::parse(&args) {
        Command::Help => {
            println!(
                "{USAGE}\n\nCheck saved configuration and configured directory metadata without writing files.\nRun 'relai-mcp-config doctor --help' for details."
            );
            ExitCode::SUCCESS
        }
        Command::Doctor(rest) => config_doctor::run(rest),
        Command::Invalid => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("This Rust configuration Doctor requires Unix.");
    ExitCode::from(69)
}
