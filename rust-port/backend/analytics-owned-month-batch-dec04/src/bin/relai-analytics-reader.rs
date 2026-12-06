#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    if relai_analytics_private_child::run_private_observer().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
