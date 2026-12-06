//! Local diagnostic, not an MCP tool or an arbitrary-worktree Git client.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn main() -> std::process::ExitCode {
    use relai_rust::git_fixture::{Case, observe};
    use std::{env, process::ExitCode};
    let mut args = env::args_os().skip(1);
    let case = args.next().and_then(|s| s.to_str().and_then(Case::named));
    let (Some(case), None) = (case, args.next()) else {
        eprintln!(
            "Expected one fixture name: unborn, clean, dirty, rename, detached, display-bound, output-limit, session, task, shared, no-policy, ambiguous, compact."
        );
        return ExitCode::from(2);
    };
    match observe(case) {
        Ok(dto) => {
            println!("{dto}");
            if dto["ok"] == true {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(_) => {
            eprintln!("Could not prepare or finalize the private Git fixture.");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
fn main() -> std::process::ExitCode {
    eprintln!("Synthetic Git execution is not available on this host.");
    std::process::ExitCode::FAILURE
}
