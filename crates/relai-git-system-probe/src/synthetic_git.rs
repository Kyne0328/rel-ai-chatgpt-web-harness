//! Only the staging fixture feature can create or invoke these sealed checks.
use crate::linux::{Authority, Limits, ProcessSpec, run_with_authority};
pub use crate::linux::{Completed, Failure, Stream};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

/// Constructed only as a private temporary directory in /tmp. There is no
/// constructor accepting an existing directory or request-controlled root.
pub struct FixtureRoot {
    dir: tempfile::TempDir,
    dev: u64,
    ino: u64,
}

impl FixtureRoot {
    pub fn create() -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("relai-owned-git-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let identity = dir.path().symlink_metadata()?;
        if !identity.is_dir() || identity.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "expected a private synthetic fixture directory",
            ));
        }
        Ok(Self {
            dir,
            dev: identity.dev(),
            ino: identity.ino(),
        })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn keep(self) -> PathBuf {
        self.dir.keep()
    }
    pub fn close(self) -> io::Result<()> {
        self.dir.close()
    }
}

// Not a parser for arbitrary path strings: this list is the full ordinary
// read allowlist in the generated worktree and cannot be augmented via CLI.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewFile {
    Brackets,
    Binary,
    Empty,
    Note,
    Rename,
}

impl ReviewFile {
    pub fn path(self) -> &'static str {
        match self {
            Self::Brackets => "a[b] 雪.txt",
            Self::Binary => "binary.dat",
            Self::Empty => "empty.txt",
            Self::Note => "note.txt",
            Self::Rename => "renamed snow.txt",
        }
    }
    pub fn from_path(path: &str) -> Option<Self> {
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

pub fn status(
    fixture: &FixtureRoot,
    exact: &[ReviewFile],
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    if exact.len() > 5 {
        return Err(Failure::InvalidInput("Too many fixture status paths."));
    }
    let mut args = git_fixture_options();
    args.extend(
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            if exact.is_empty() {
                "--untracked-files=normal"
            } else {
                "--untracked-files=all"
            },
            "--ignore-submodules=all",
        ]
        .into_iter()
        .map(OsString::from),
    );
    if !exact.is_empty() {
        args.push("--".into());
        args.extend(
            exact
                .iter()
                .map(|file| format!(":(literal){}", file.path()).into()),
        );
    }
    run_fixture_git(fixture, &args, max_stdout, timeout, cancel)
}

/// The enum admits only ordinary fixture leaves (never .env, paths from argv,
/// absolute paths, directories or external diff/text conversion).
pub fn diff(
    fixture: &FixtureRoot,
    files: &[ReviewFile],
    staged: bool,
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    if files.is_empty() || files.len() > 5 {
        return Err(Failure::InvalidInput(
            "Git review requires bounded fixture paths",
        ));
    }
    let mut args = git_fixture_options();
    args.extend(
        [
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--no-color",
        ]
        .into_iter()
        .map(OsString::from),
    );
    if staged {
        args.push("--staged".into());
    }
    args.push("--".into());
    args.extend(
        files
            .iter()
            .map(|file| OsString::from(format!(":(literal){}", file.path()))),
    );
    run_fixture_git(fixture, &args, max_stdout, timeout, cancel)
}

fn git_fixture_options() -> Vec<OsString> {
    [
        "--git-dir=.git",
        "--work-tree=.",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.preloadIndex=false",
        "-c",
        "index.threads=1",
        "-c",
        "status.submoduleSummary=false",
        "-c",
        "core.excludesFile=/dev/null",
        "-c",
        "core.attributesFile=/dev/null",
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

fn run_fixture_git(
    fixture: &FixtureRoot,
    args: &[OsString],
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    run_with_authority(
        &ProcessSpec {
            executable: Path::new("/usr/bin/git"),
            cwd: fixture.path(),
            args,
        },
        Limits {
            timeout,
            max_stdout,
            max_stderr: 8192,
        },
        cancel,
        Authority::SyntheticGit {
            dev: fixture.dev,
            ino: fixture.ino,
        },
    )
}
