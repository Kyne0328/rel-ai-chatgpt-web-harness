//! Fixed, machine-local Git version observation. Neither the executable nor
//! arguments, environment, workspace and cwd are caller-controlled.
//! Run on a blocking worker. No process is started on unsupported platforms.

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod linux;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod version;

/// Sample the fixed system Git with bounded output and no workspace access.
/// Return no version on unsupported hosts, failure or unconfirmed cleanup.
pub fn probe_system_git_version() -> Option<String> {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    {
        version::probe()
    }
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    None
}

#[cfg(all(
    feature = "fixture-git",
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
))]
pub mod synthetic_git;

#[cfg(all(
    feature = "staged-test-driver",
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
))]
#[doc(hidden)]
pub fn run_staged_fixture_tests() {
    linux::owned_process_self_test::main();
}
