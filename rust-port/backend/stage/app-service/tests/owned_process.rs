//! Fixed standalone harness driver preserved for existing synthetic gates.
fn main() {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    relai_git_system_probe::run_staged_fixture_tests();
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    println!("owned_process: unsupported platform; no native backend tested");
}
