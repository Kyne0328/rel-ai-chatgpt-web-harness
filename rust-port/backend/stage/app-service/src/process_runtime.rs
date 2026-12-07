//! Staged synthetic Git callers only. Process lifetime has one canonical owner.
use relai_git_system_probe::synthetic_git;
use std::{sync::atomic::AtomicBool, time::Duration};
pub(crate) use synthetic_git::{Completed, Failure, Stream};

// Only a sealed, internally-created synthetic repository can reach these
// commands. No inherited config, templates, helpers, PATH, or caller argv.
pub(crate) fn run_git_fixture_status(
    fixture: &crate::git_fixture::FixtureRoot,
    max_stdout: usize,
) -> Result<Completed, Failure> {
    run_git_review_fixture_status(
        fixture,
        &[],
        max_stdout,
        Duration::from_millis(1500),
        &AtomicBool::new(false),
    )
}

pub(crate) fn run_git_review_fixture_status(
    fixture: &crate::git_fixture::FixtureRoot,
    exact: &[crate::git_fixture::ReviewFile],
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    use crate::git_observation::{Options, Porcelain, plan};
    if exact.len() > 5 {
        return Err(Failure::InvalidInput("Too many fixture status paths."));
    }
    let paths: Vec<_> = exact.iter().map(|file| file.path().to_owned()).collect();
    let status = plan(
        fixture.path(),
        Options {
            version: Porcelain::V2,
            max_output_bytes: Some(max_stdout),
            paths: (!paths.is_empty()).then_some(paths.as_slice()),
            ..Default::default()
        },
    )
    .map_err(Failure::BeforeStart)?;
    synthetic_git::status(
        &fixture.0,
        exact,
        status.max_output_bytes,
        timeout.min(status.timeout),
        cancel,
    )
}

pub(crate) fn run_git_review_fixture_diff(
    fixture: &crate::git_fixture::FixtureRoot,
    files: &[crate::git_fixture::ReviewFile],
    staged: bool,
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    synthetic_git::diff(&fixture.0, files, staged, max_stdout, timeout, cancel)
}
