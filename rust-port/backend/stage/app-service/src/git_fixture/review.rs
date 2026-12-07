//! A fixed, synthetic review of one private worktree. Only statically known
//! ordinary leaves can reach Git's diff command or the untracked preview.
use super::{Case, FixtureRoot, create, decoded, parse_complete, review_scope::ReviewScope};
use crate::{
    git_observation::status_without_session,
    git_status::GitStatus,
    process_runtime::{
        Completed, Failure, run_git_review_fixture_diff, run_git_review_fixture_status,
    },
};
use relai_review_presentation::{
    BUDGET_EXHAUSTED, DisplayLabel, ReviewLimit, Untracked, UntrackedStep, clip_text,
    next_untracked,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewCase {
    Clean,
    Workspace,
    Staged,
    Literal,
    PrefixLimit,
    OutputLimit,
    Cancelled,
    Task,
    TaskLiteral,
    Operation,
    EmptyTask,
    TaskDenied,
    InventoryLimit,
}

impl ReviewCase {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "clean" => Self::Clean,
            "workspace" => Self::Workspace,
            "staged" => Self::Staged,
            "literal" => Self::Literal,
            "prefix-limit" => Self::PrefixLimit,
            "output-limit" => Self::OutputLimit,
            "cancelled" => Self::Cancelled,
            "task" => Self::Task,
            "task-literal" => Self::TaskLiteral,
            "operation" => Self::Operation,
            "empty-task" => Self::EmptyTask,
            "task-denied" => Self::TaskDenied,
            "inventory-limit" => Self::InventoryLimit,
            _ => return None,
        })
    }
}

// Not a parser for arbitrary path strings: this list is the full ordinary
// read allowlist in the generated worktree and cannot be augmented via CLI.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReviewFile {
    Brackets,
    Binary,
    Empty,
    Note,
    Rename,
}

impl ReviewFile {
    pub(crate) fn path(self) -> &'static str {
        match self {
            Self::Brackets => "a[b] 雪.txt",
            Self::Binary => "binary.dat",
            Self::Empty => "empty.txt",
            Self::Note => "note.txt",
            Self::Rename => "renamed snow.txt",
        }
    }
    fn from_path(path: &str) -> Option<Self> {
        [
            Self::Brackets,
            Self::Binary,
            Self::Empty,
            Self::Note,
            Self::Rename,
        ]
        .into_iter()
        .find(|file| file.path() == path)
    }
}

const SECRET_SAMPLE: &str = ".env";
const SECRET_OBJECT: &str =
    "eJxLyslPUjAxY3DzjAgJDXKND/cM8XMNDrYtLklMT03RLU7NK8nMS83RzUstSy3SzczTTclMS+MCAONQEkI=";
const STAGED: &str = "RElSQwAAAAIAAAADAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAALji1Z3b8+UvBO49aDAMwYOq96vKXAAQuZW52AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABs4BNiUDC6jbqQb3VpZ/npyjlEZKAAhub3RlLnR4dAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABfgKTdHmHwmmLU+wa3oq++N5NVMKABByZW5hbWVkIHNub3cudHh0AACpiM3BcqZH21huW6P6fPaRVOfbdA==";

fn review_root(case: ReviewCase) -> io::Result<FixtureRoot> {
    let root = create(if case == ReviewCase::Clean {
        Case::Clean
    } else {
        Case::Rename
    })?;
    if case != ReviewCase::Clean {
        let path = root.path();
        fs::create_dir(path.join(".git/objects/38"))?;
        fs::write(
            path.join(".git/objects/38/b56776fcf94bc13b8f5a0c033060eabdeaf297"),
            decoded(SECRET_OBJECT)?,
        )?;
        fs::write(path.join(".git/index"), decoded(STAGED)?)?;
        fs::write(
            path.join(SECRET_SAMPLE),
            "FIXTURE_WITNESS=unstaged-sentinel-never-in-diff\n",
        )?;
        fs::write(path.join(ReviewFile::Note.path()), "new tracked line\n")?;
        fs::write(path.join(ReviewFile::Binary.path()), [0, 0xa1, 0xde])?;
        fs::write(path.join(ReviewFile::Empty.path()), [])?;
        fs::write(
            path.join(ReviewFile::Brackets.path()),
            if case == ReviewCase::PrefixLimit {
                "rain 雪\r\n".repeat(400)
            } else {
                "show first\r\nshow second 雪\r\n".into()
            },
        )?;
        fs::create_dir(path.join("nested"))?;
        fs::write(
            path.join("nested/opaque.txt"),
            "nested-sentinel-never-in-diff",
        )?;
    }
    Ok(root)
}

#[derive(Debug)]
enum ReviewError {
    Process(&'static str, Failure),
    Incomplete(&'static str),
    OutsideScope,
}

impl ReviewError {
    fn label(&self) -> &'static str {
        match self {
            Self::Incomplete(phase) | Self::Process(phase, _) => phase,
            Self::OutsideScope => "scope",
        }
    }
    fn message(&self) -> &'static str {
        match self {
            Self::Process(_, Failure::OutputLimit(_)) => {
                "Git review exceeded the internal output limit."
            }
            Self::Process(_, Failure::Cancelled | Failure::CancelledBeforeStart) => {
                "Git review cancelled."
            }
            Self::Process(_, Failure::TimedOut | Failure::TimedOutBeforeStart) => {
                "Git review timed out."
            }
            Self::Process(_, Failure::Quarantined | Failure::CleanupUnconfirmed(_)) => {
                "Git review termination is unconfirmed."
            }
            Self::OutsideScope => {
                "Path 'a[b] 雪.txt' is outside the task-owned review scope. Pass scope:'workspace' to explicitly widen this review."
            }
            _ => "Git review did not settle with complete evidence.",
        }
    }
}

fn complete_output(
    result: Result<Completed, Failure>,
    phase: &'static str,
) -> Result<Vec<u8>, ReviewError> {
    let completed = result.map_err(|failure| ReviewError::Process(phase, failure))?;
    if !completed.status.success() || !completed.stderr.is_empty() {
        return Err(ReviewError::Incomplete(phase));
    }
    Ok(completed.stdout)
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn append_untracked(
    root: &FixtureRoot,
    untracked: impl IntoIterator<Item = ReviewFile>,
    diff: &mut String,
    max_display: usize,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<(bool, bool), ReviewError> {
    let mut truncated = false;
    let mut omitted = false;
    for file in untracked {
        let _ = remaining(deadline, cancel, "untracked")?;
        let allowance = max_display.saturating_sub(diff.len());
        let budget = match next_untracked(allowance).ok_or(ReviewError::Incomplete("untracked"))? {
            UntrackedStep::Exhausted => {
                diff.push_str(BUDGET_EXHAUSTED);
                truncated = true;
                break;
            }
            UntrackedStep::Read(budget) => budget,
        };
        let label = DisplayLabel::new(file.path()).ok_or(ReviewError::Incomplete("untracked"))?;
        let captured = read_preview(root, file, budget.prefix_ceiling(label));
        let source = match &captured {
            Ok((bytes, incomplete)) => Untracked::Captured {
                label,
                bytes,
                incomplete: *incomplete,
            },
            Err(_) => Untracked::Unavailable,
        };
        let rendered = budget
            .render(source, |text| diff.push_str(text))
            .ok_or(ReviewError::Incomplete("untracked"))?;
        truncated |= rendered.truncated;
        omitted |= rendered.read_omitted;
    }
    Ok((truncated, omitted))
}

fn read_preview(
    root: &FixtureRoot,
    file: ReviewFile,
    max_read: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let descriptor = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.path().join(file.path()))?;
    let stat = descriptor.metadata()?;
    if !stat.is_file() || stat.nlink() != 1 {
        return Err(io::Error::other("Expected a private regular fixture file."));
    }
    let mut bytes = Vec::new();
    descriptor
        .take((max_read as u64).min(stat.len()))
        .read_to_end(&mut bytes)?;
    let partial = (bytes.len() as u64) < stat.len();
    Ok((bytes, partial))
}

fn remaining(
    deadline: Instant,
    cancel: &AtomicBool,
    phase: &'static str,
) -> Result<Duration, ReviewError> {
    if cancel.load(Ordering::Acquire) {
        return Err(ReviewError::Process(phase, Failure::CancelledBeforeStart));
    }
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        return Err(ReviewError::Process(phase, Failure::TimedOutBeforeStart));
    }
    Ok(duration)
}

fn opaque(entry: &crate::git_status::Entry) -> bool {
    entry.index == '?' && entry.worktree == '?' && entry.path.ends_with('/')
}

fn status(
    root: &FixtureRoot,
    exact: &[ReviewFile],
    cap: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    phase: &'static str,
) -> Result<GitStatus, ReviewError> {
    let bytes = complete_output(
        run_git_review_fixture_status(
            root,
            exact,
            cap,
            remaining(deadline, cancel, phase)?,
            cancel,
        ),
        phase,
    )?;
    let parsed = parse_complete(&bytes).map_err(|_| ReviewError::Incomplete(phase))?;
    if !exact.is_empty()
        && parsed
            .entries
            .iter()
            .any(|entry| !exact.iter().any(|file| file.path() == entry.path))
    {
        return Err(ReviewError::Incomplete(phase));
    }
    Ok(parsed)
}

fn review(root: &FixtureRoot, case: ReviewCase, cancel: &AtomicBool) -> Result<Value, ReviewError> {
    let staged = case == ReviewCase::Staged;
    let scope = match case {
        ReviewCase::Literal => ReviewScope::literal(),
        ReviewCase::Task | ReviewCase::InventoryLimit => ReviewScope::task(false),
        ReviewCase::TaskLiteral => ReviewScope::task(true),
        ReviewCase::Operation => ReviewScope::operation(),
        ReviewCase::EmptyTask => ReviewScope::empty(),
        ReviewCase::TaskDenied => ReviewScope::denied(),
        _ => ReviewScope::default(),
    };
    if !scope.is_allowed() {
        return Err(ReviewError::OutsideScope);
    }
    let max_display = if case == ReviewCase::PrefixLimit {
        1000
    } else {
        1024 * 1024
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let exact = scope.exact_status_paths();
    let mut scoped = status(root, exact, 512 * 1024, deadline, cancel, "status")?;
    let excluded = if let Some(task) = &scope.task {
        let collect = |inventory: &GitStatus| {
            let mut paths: Vec<_> = inventory
                .entries
                .iter()
                .filter(|entry| {
                    !opaque(entry) && !task.paths.iter().any(|file| file.path() == entry.path)
                })
                .map(|entry| entry.path.clone())
                .collect();
            paths.sort_unstable();
            paths.dedup();
            paths
        };
        if exact.is_empty() {
            Some(collect(&scoped))
        } else {
            // Separate metadata-only receipt. Failure must never widen the
            // exact patch path list or masquerade as an empty inventory.
            let cap = if case == ReviewCase::InventoryLimit {
                8
            } else {
                512 * 1024
            };
            match status(root, &[], cap, deadline, cancel, "inventory") {
                Ok(inventory) => Some(collect(&inventory)),
                Err(
                    error @ ReviewError::Process(
                        _,
                        Failure::Cancelled
                        | Failure::CancelledBeforeStart
                        | Failure::CleanupUnconfirmed(_)
                        | Failure::Quarantined,
                    ),
                ) => return Err(error),
                Err(_) => None,
            }
        }
    } else {
        Some(
            scoped
                .entries
                .iter()
                .filter(|entry| opaque(entry))
                .map(|entry| entry.path.clone())
                .collect(),
        )
    };
    scoped.entries.retain(|entry| {
        !opaque(entry)
            && scope
                .task
                .as_ref()
                .is_none_or(|task| task.paths.iter().any(|file| file.path() == entry.path))
    });
    if scoped
        .entries
        .iter()
        .any(|entry| entry.path != SECRET_SAMPLE && ReviewFile::from_path(&entry.path).is_none())
    {
        return Err(ReviewError::Incomplete("status"));
    }
    let mut files: Vec<_> = scoped
        .entries
        .iter()
        .filter_map(|e| ReviewFile::from_path(&e.path))
        .collect();
    files.sort_unstable();
    files.dedup();
    let mut diff = String::new();
    if !files.is_empty() {
        let cap = if case == ReviewCase::OutputLimit {
            8
        } else {
            max_display
        };
        let bytes = complete_output(
            run_git_review_fixture_diff(
                root,
                &files,
                staged,
                cap,
                remaining(deadline, cancel, "diff")?,
                cancel,
            ),
            "diff",
        )?;
        diff = trim_js(std::str::from_utf8(&bytes).map_err(|_| ReviewError::Incomplete("diff"))?)
            .into();
    }
    let (short_preview, omitted) = if staged {
        (false, false)
    } else {
        let untracked = files.into_iter().filter(|f| {
            scoped
                .entries
                .iter()
                .any(|e| e.path == f.path() && e.index == '?' && e.worktree == '?')
        });
        append_untracked(root, untracked, &mut diff, max_display, deadline, cancel)?
    };
    let _ = remaining(deadline, cancel, "result")?;
    let display_limit =
        ReviewLimit::integer(max_display).ok_or(ReviewError::Incomplete("result"))?;
    Ok(receipt(
        &scoped,
        &scope,
        staged,
        excluded,
        diff,
        display_limit,
        short_preview,
        omitted,
    ))
}

#[allow(clippy::too_many_arguments)]
fn receipt(
    scoped: &GitStatus,
    scope: &ReviewScope,
    staged: bool,
    excluded: Option<Vec<String>>,
    diff: String,
    display_limit: ReviewLimit<'_>,
    short_preview: bool,
    omitted: bool,
) -> Value {
    let status = status_without_session("fixture", Ok(scoped), usize::MAX);
    let mut reviewed: Vec<_> = scoped
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    reviewed.sort_unstable();
    reviewed.dedup();
    let clipped = clip_text(&diff, display_limit);
    let diff_truncated = short_preview || clipped.marker.is_some();
    let bounded = match clipped.marker {
        Some(marker) => format!("{}{marker}", clipped.prefix),
        None => clipped.prefix.into(),
    };
    let mut hash = Sha256::new();
    hash.update(diff.as_bytes());
    hash.update(b"[]"); // No sensitive values or separate redaction report.
    let mut result = json!({
        "ok":true, "workspace":"fixture", "staged":staged, "redactSensitive":false,
        "reviewScope":scope.label(), "reviewedScope":scope.label(), "reviewHash":format!("{:x}",hash.finalize()),
        "reviewedFiles":reviewed, "excludedWorkspaceFilesComplete":excluded.is_some(),
        "status":status["status"], "branch":status["branch"], "aheadBehind":status["aheadBehind"],
        "statusEntries":status["statusEntries"], "sessionChangedFiles":[], "baselineChangedFiles":[],
        "untrackedSessionFiles":[], "untrackedBaselineFiles":[],
        "diff":bounded, "diffTruncated":diff_truncated, "untrackedReadOmitted":omitted,
        "sensitiveReview":[], "sensitiveValuesReturned":false, "exitCode":0,
    });
    if let Some(excluded) = excluded {
        result["excludedWorkspaceFiles"] = json!(excluded);
    }
    if let Some(file) = scope.target {
        result["path"] = json!(file.path());
    }
    if let Some(task) = &scope.task {
        result["scopeGranularity"] = json!("path");
        let mut mixed: Vec<_> = task
            .mixed
            .iter()
            .map(|file| file.path())
            .filter(|p| reviewed.contains(p))
            .collect();
        mixed.sort_unstable();
        mixed.dedup();
        result["mixedOwnershipPaths"] = json!(mixed);
        if !mixed.is_empty() {
            result["mixedOwnershipWarning"] = json!(
                "Paths with mixed ownership include all their hunks. Path filtering cannot separate task changes from unrelated changes within one file."
            );
        }
        if task.uncertain {
            result["scopeUncertain"] = json!(true);
            result["scopeWarning"] = json!(
                "Task change tracking is incomplete; other changes may exist. Do not assume this scoped review proves no other files changed."
            );
        }
    }
    result
}

#[cfg(test)]
pub(super) fn assert_review_is_read_only() {
    use super::tests::snapshot;
    use std::collections::BTreeMap;
    for case in [
        ReviewCase::Clean,
        ReviewCase::Workspace,
        ReviewCase::Staged,
        ReviewCase::Literal,
        ReviewCase::PrefixLimit,
        ReviewCase::OutputLimit,
        ReviewCase::Cancelled,
        ReviewCase::Task,
        ReviewCase::TaskLiteral,
        ReviewCase::Operation,
        ReviewCase::EmptyTask,
        ReviewCase::TaskDenied,
        ReviewCase::InventoryLimit,
    ] {
        let root = review_root(case).unwrap();
        assert_eq!(root.path().metadata().unwrap().mode() & 0o077, 0);
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        snapshot(root.path(), root.path(), &mut before);
        let result = review(&root, case, &AtomicBool::new(case == ReviewCase::Cancelled));
        match case {
            ReviewCase::OutputLimit => assert!(matches!(
                result,
                Err(ReviewError::Process("diff", Failure::OutputLimit(_)))
            )),
            ReviewCase::Cancelled => assert!(matches!(
                result,
                Err(ReviewError::Process(
                    "status",
                    Failure::CancelledBeforeStart
                ))
            )),
            ReviewCase::TaskDenied => assert!(matches!(result, Err(ReviewError::OutsideScope))),
            ReviewCase::InventoryLimit => {
                let receipt = result.unwrap();
                assert_eq!(receipt["excludedWorkspaceFilesComplete"], false);
                assert!(receipt.get("excludedWorkspaceFiles").is_none());
                assert_eq!(receipt["reviewedFiles"], json!(["a[b] 雪.txt", "note.txt"]));
            }
            _ => assert!(result.is_ok(), "{case:?}: {result:?}"),
        }
        snapshot(root.path(), root.path(), &mut after);
        assert_eq!(before, after, "{case:?}");
    }
}

/// Runs only named, crate-owned fixtures. Failed or incomplete child output
/// is never returned, even when the release's generic diff would show a prefix.
pub fn observe_review(case: ReviewCase) -> io::Result<Value> {
    let root = review_root(case)?;
    let result = review(&root, case, &AtomicBool::new(case == ReviewCase::Cancelled));
    if matches!(
        result,
        Err(ReviewError::Process(_, Failure::CleanupUnconfirmed(_)))
    ) {
        let _ = root.0.keep();
    } else {
        root.0.close()?;
    }
    Ok(match result {
        Ok(value) => value,
        Err(error) => {
            json!({"ok":false,"workspace":"fixture","phase":error.label(),"error":error.message()})
        }
    })
}
