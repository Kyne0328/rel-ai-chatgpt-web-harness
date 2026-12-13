//! Machine-local Git observations. The fixed version check accepts no caller
//! inputs; the worktree metadata observer instead requires an independently
//! authorized project root and never starts a process.

/// Descriptor-only Git layout and branch-label observations.
pub mod worktree;

/// Stable, exact index facts from a descriptor already held by the managed owner.
/// Does not acquire a grant, open a path, run Git, or write an index.
#[cfg(all(target_os = "linux", feature = "owned-index-observer"))]
pub mod tracked_index;

/// Exact live loose object/worktree facts, underneath independently held
/// managed authority. Carries only read evidence, never a writer or grant.
#[cfg(all(target_os = "linux", feature = "owned-index-observer"))]
pub mod tracked_blob;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(
    target_os = "macos",
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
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
    #[cfg(target_os = "macos")]
    {
        macos::probe()
    }
    #[cfg(not(any(
        target_os = "macos",
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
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
