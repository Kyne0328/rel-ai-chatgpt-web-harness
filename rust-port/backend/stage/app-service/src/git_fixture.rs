//! Linux x86-64 diagnostic only. These cases create private, disposable
//! worktrees with known bytes. Nothing here accepts a caller's workspace,
//! executable, Git config, revision, ref, path, environment or command.
mod review;
mod review_scope;
pub(crate) use review::ReviewFile;
pub use review::{ReviewCase, observe_review};

use crate::{
    git_observation::{Ownership, compact_repository_status, status_with_ownership},
    git_status::{self, GitStatus},
    process_runtime::{Failure, Stream, run_git_fixture_status},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Unborn,
    Clean,
    Dirty,
    Rename,
    Detached,
    DisplayBound,
    OutputLimit,
    Session,
    Task,
    Shared,
    NoPolicy,
    Ambiguous,
    Compact,
}

impl Case {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "unborn" => Self::Unborn,
            "clean" => Self::Clean,
            "dirty" => Self::Dirty,
            "rename" => Self::Rename,
            "detached" => Self::Detached,
            "display-bound" => Self::DisplayBound,
            "output-limit" => Self::OutputLimit,
            "session" => Self::Session,
            "task" => Self::Task,
            "shared" => Self::Shared,
            "no-policy" => Self::NoPolicy,
            "ambiguous" => Self::Ambiguous,
            "compact" => Self::Compact,
            _ => return None,
        })
    }
}

impl Case {
    fn worktree(self) -> Self {
        match self {
            Self::Session
            | Self::Task
            | Self::Shared
            | Self::NoPolicy
            | Self::Ambiguous
            | Self::Compact => Self::Dirty,
            other => other,
        }
    }

    // The released oracle writes real disposable policy/ledger rows to derive
    // these facts. Rust tests only their display projection, not ledger access.
    fn ownership(self) -> Ownership<'static> {
        let baseline: &[&str] = &["note.txt", "nested/"];
        let touched: &[&str] = &["note.txt", "a[b] 雪.txt"];
        match self {
            Self::Session | Self::Compact => Ownership {
                baseline: Some(baseline),
                ..Default::default()
            },
            Self::Task | Self::Shared | Self::NoPolicy => Ownership {
                baseline: if self == Self::NoPolicy {
                    None
                } else {
                    Some(baseline)
                },
                claimed: touched,
                conflicting: if self == Self::Shared {
                    touched
                } else {
                    &["note.txt"]
                },
                task_touched: Some(touched),
            },
            _ => Ownership::default(),
        }
    }
}

// These are Git's ordinary zlib loose objects for "hello\n", "move\n", their
// tree and the deterministic test commit. The independent release replay makes
// the same objects using standard Git plumbing, without reading these bytes.
const HEAD: &str = "94e75f3875cc2578a4ae4d41ce4ba9b8e044240c";
const OBJECTS: &[(&str, &str)] = &[
    (
        "ce/013625030ba8dba906f756967f9e9ca394464a",
        "eJxLyslPUjBjyEjNycnnAgAdxQQU",
    ),
    (
        "f8/0a4dd1e61f09a62d4fb06b7a2afbe37935530a",
        "eJxLyslPUjBlyM0vS+UCABmWA7Y=",
    ),
    (
        "55/0359da8b3081f697c556c84289e882c65f4456",
        "eJwrKUpNVTA3ZDA0MDAzMVHIyy9J1SupKGE4x2imysy94vZKtu9h0+rnzVk8xc0LqiY/JwWs5AeX78Vn8pzLdP03ZFdp/X5caRrMBQAkxRyt",
    ),
    (
        "94/e75f3875cc2578a4ae4d41ce4ba9b8e044240c",
        "eJxLzs/NzSxRMDQ3YSgpSk1VMDU1MDa1TEm0SDI2sDBMM7M0TzY1NUu2MDGysEy1sDBKNjNNMzExNeNKLC3JyC9ScMusKCktSlWwSYMwHFIrEnMLclL1MvPKEnMyU+yARhtAgYI2iORKBltZkkqWZi6oUi4AbFo4ow==",
    ),
];
// V2 indices with zeroed stat cache fields, regular file mode, and SHA-1
// checksums. Rename has the same staged blob under "renamed snow.txt".
const INDEX: &str = "RElSQwAAAAIAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABs4BNiUDC6jbqQb3VpZ/npyjlEZKAAhub3RlLnR4dAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABfgKTdHmHwmmLU+wa3oq++N5NVMKAAdvbGQudHh0AAAAoXpa21ALJf3NO9HlzRlVSSF2boM=";
const RENAME_INDEX: &str = "RElSQwAAAAIAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABs4BNiUDC6jbqQb3VpZ/npyjlEZKAAhub3RlLnR4dAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABfgKTdHmHwmmLU+wa3oq++N5NVMKABByZW5hbWVkIHNub3cudHh0AAA1Zf2x+t3E2dMiXNnLQjedoxtKUA==";

/// Sealed witness: code outside this module can borrow but cannot construct
/// one from an existing directory or inspect/select the temporary parent.
pub(crate) struct FixtureRoot(tempfile::TempDir);

impl FixtureRoot {
    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }
}

fn decoded(s: &str) -> io::Result<Vec<u8>> {
    STANDARD.decode(s).map_err(io::Error::other)
}

fn create(case: Case) -> io::Result<FixtureRoot> {
    let case = case.worktree();
    // Do not honor TMPDIR (it may name a user-selected workspace).
    let temp = tempfile::Builder::new()
        .prefix("relai-owned-git-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let root = temp.path();
    let dot = root.join(".git");
    fs::create_dir_all(dot.join("objects"))?;
    fs::create_dir_all(dot.join("refs/heads"))?;
    fs::write(
        dot.join("config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n",
    )?;
    fs::write(
        dot.join("HEAD"),
        if case == Case::Detached {
            format!("{HEAD}\n")
        } else {
            "ref: refs/heads/main\n".into()
        },
    )?;
    if case != Case::Unborn {
        for (name, bytes) in OBJECTS {
            let dest = dot.join("objects").join(name);
            fs::create_dir(dest.parent().expect("static object path"))?;
            fs::write(dest, decoded(bytes)?)?;
        }
        fs::write(dot.join("refs/heads/main"), format!("{HEAD}\n"))?;
        fs::write(
            dot.join("index"),
            decoded(if case == Case::Rename {
                RENAME_INDEX
            } else {
                INDEX
            })?,
        )?;
        fs::write(
            root.join("note.txt"),
            if case == Case::Dirty {
                "changed\n"
            } else {
                "hello\n"
            },
        )?;
        if case == Case::Rename {
            fs::write(root.join("renamed snow.txt"), "move\nedited\n")?;
        } else if case != Case::Dirty {
            fs::write(root.join("old.txt"), "move\n")?;
        }
    }
    if case == Case::Dirty {
        fs::create_dir(root.join("nested"))?;
        fs::write(root.join("nested/notice.txt"), "not shown recursively\n")?;
        fs::write(root.join("a[b] 雪.txt"), "untracked\n")?;
    }
    if case == Case::DisplayBound {
        for n in 0..72 {
            fs::write(root.join(format!("note-{n:03}-雪雪雪.txt")), "fixture\n")?;
        }
    }
    Ok(FixtureRoot(temp))
}

fn parse_complete(bytes: &[u8]) -> Result<GitStatus, &'static str> {
    const INCOMPLETE: &str = "Git observation did not settle with complete output.";
    // Status here always requests branch headers, v2 and a final NUL.
    if !bytes.starts_with(b"# branch.oid ") || !bytes.ends_with(&[0]) {
        return Err(INCOMPLETE);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| INCOMPLETE)?;
    let parsed = git_status::parse(text)?;
    if parsed.head.is_none() || parsed.branch.is_none() {
        return Err(INCOMPLETE);
    }
    Ok(parsed)
}

fn read(root: &FixtureRoot, case: Case) -> Result<GitStatus, Failure> {
    let cap = if case == Case::OutputLimit {
        8
    } else {
        512 * 1024
    };
    let result = run_git_fixture_status(root, cap)?;
    if !result.status.success() {
        return Err(Failure::Io(io::Error::other("Git status failed.")));
    }
    parse_complete(&result.stdout).map_err(|e| Failure::Io(io::Error::other(e)))
}

/// Exercise only a crate-generated synthetic repository, then remove it.
/// Observation failures have the same shape as a no-session release receipt
/// with empty evidence. No failed process output is returned or logged.
pub fn observe(case: Case) -> io::Result<Value> {
    let fixture = create(case)?;
    let cap = if case == Case::DisplayBound {
        1000
    } else {
        1_048_576
    };
    let observation = read(&fixture, case);
    let status = match &observation {
        Ok(parsed) => Ok(parsed),
        Err(Failure::OutputLimit(Stream::Stdout)) => {
            Err("Git status exceeded the internal output limit.")
        }
        Err(reason) => {
            let message = match reason {
                Failure::PolicySignal => "Git status blocked by the single-process policy.",
                Failure::TimedOut | Failure::TimedOutBeforeStart => "Git status timed out.",
                Failure::CleanupUnconfirmed(_) | Failure::Quarantined => {
                    "Git observation termination is unconfirmed."
                }
                _ => "Git status failed.",
            };
            Err(message)
        }
    };
    let response = status_with_ownership("fixture", status, cap, case.ownership());
    let response = if case == Case::Compact {
        compact_repository_status(&response, false)
    } else {
        response
    };
    if matches!(observation, Err(Failure::CleanupUnconfirmed(_))) {
        // Do not tear down input beneath a child with uncertain termination.
        // The owned-process slot remains quarantined, with no fallback.
        let _ = fixture.0.keep();
    } else {
        fixture.0.close()?;
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, path::PathBuf, time::SystemTime};

    pub(super) fn snapshot(
        dir: &Path,
        prefix: &Path,
        out: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
    ) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            if meta.is_dir() {
                snapshot(&path, prefix, out);
            } else {
                assert!(meta.is_file());
                out.insert(
                    path.strip_prefix(prefix).unwrap().into(),
                    (fs::read(&path).unwrap(), meta.modified().unwrap()),
                );
            }
        }
    }

    #[test]
    fn read_does_not_write_fixture_files_and_failure_exposes_no_evidence() {
        for case in [
            Case::Unborn,
            Case::Clean,
            Case::Dirty,
            Case::Rename,
            Case::Detached,
            Case::DisplayBound,
            Case::OutputLimit,
        ] {
            let root = create(case).unwrap();
            assert_eq!(
                root.path().metadata().unwrap().permissions().mode() & 0o077,
                0
            );
            let mut before = BTreeMap::new();
            let mut after = BTreeMap::new();
            snapshot(root.path(), root.path(), &mut before);
            let result = read(&root, case);
            if case == Case::OutputLimit {
                assert!(
                    matches!(result, Err(Failure::OutputLimit(Stream::Stdout))),
                    "{result:?}"
                );
            } else {
                assert!(result.is_ok(), "{case:?} {result:?}");
            }
            snapshot(root.path(), root.path(), &mut after);
            assert_eq!(before, after);
        }
        let failed = observe(Case::OutputLimit).unwrap();
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["status"], "");
        assert_eq!(failed["changedFiles"], serde_json::json!([]));
        assert!(failed.get("repositoryHead").is_none());
        // These fixtures share one host-owned process slot. Exercise review
        // in this same serial test rather than competing from another test.
        review::assert_review_is_read_only();
    }

    #[test]
    fn incomplete_snapshots_are_not_clean() {
        for data in [
            &b""[..],
            b"# branch.oid (initial)\0",
            b"# branch.oid (initial)\0# branch.head main",
            b"?? test\0",
        ] {
            assert!(parse_complete(data).is_err());
        }
    }
}
