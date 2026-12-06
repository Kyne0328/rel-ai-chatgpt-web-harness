//! Local synthetic diagnostic; this is not a registered MCP operation.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn main() -> std::process::ExitCode {
    use relai_rust::git_fixture::{ReviewCase, observe_review};
    use std::{env, process::ExitCode};
    let mut args = env::args_os().skip(1);
    let case = args
        .next()
        .and_then(|arg| arg.to_str().and_then(ReviewCase::named));
    let (Some(case), None) = (case, args.next()) else {
        eprintln!(
            "Expected one fixture name: clean, workspace, staged, literal, prefix-limit, output-limit, cancelled, task, task-literal, operation, empty-task, task-denied, inventory-limit."
        );
        return ExitCode::from(2);
    };
    match observe_review(case) {
        Ok(dto) => {
            println!("{dto}");
            if dto["ok"] == true {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(_) => {
            eprintln!("Could not prepare or finalize the private review fixture.");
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
    eprintln!("Synthetic Git review is not available on this host.");
    std::process::ExitCode::FAILURE
}
