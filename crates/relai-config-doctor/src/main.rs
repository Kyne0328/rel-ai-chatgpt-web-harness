//! Opt-in read-only CLI role. Install as relai-mcp-config, not alongside the
//! standalone developer configuration-management binary.
use std::process::ExitCode;

#[cfg(any(unix, windows))]
mod installed_config_doctor_args;

#[cfg(any(unix, windows))]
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
        Command::Doctor(rest) => relai_config_doctor::run_doctor(rest),
        Command::Invalid => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn main() -> ExitCode {
    eprintln!("This Rust configuration Doctor is unavailable on this platform.");
    ExitCode::from(69)
}
