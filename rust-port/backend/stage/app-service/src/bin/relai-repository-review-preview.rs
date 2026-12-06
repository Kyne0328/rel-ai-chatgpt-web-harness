//! Local fixed-request synthetic dashboard handoff, not an MCP tool.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn main() -> std::process::ExitCode {
    use relai_rust::repository_review_preview::{MAX_REQUEST_BYTES, Preset, observe};
    use std::{
        env,
        io::{self, Read, Write},
        process::ExitCode,
    };
    let mut request = Vec::new();
    let preset = (env::args_os().len() == 1)
        .then(|| {
            io::stdin()
                .lock()
                .take((MAX_REQUEST_BYTES + 1) as u64)
                .read_to_end(&mut request)
        })
        .and_then(Result::ok)
        .and_then(|_| Preset::from_request(&request));
    match preset {
        Some(preset) => {
            if writeln!(io::stdout().lock(), "{}", observe(preset)).is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        None => {
            eprintln!("Expected one fixed synthetic repository review request.");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
fn main() -> std::process::ExitCode {
    eprintln!("Synthetic repository review is unavailable on this platform.");
    std::process::ExitCode::FAILURE
}
