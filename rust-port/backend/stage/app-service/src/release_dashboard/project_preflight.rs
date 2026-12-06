//! Advisory read for the released Projects form. Only the Dashboard's already
//! exposed, exact source roots can be sampled. This neither approves drafts
//! nor changes config, native picker, workspace grants or process state.
use super::{events::Events, locked_response};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rustix::fs::{self, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const MAX_PATH_BYTES: usize = 4095;
const MAX_ENCODED_BYTES: usize = 3 * MAX_PATH_BYTES;
const UNAVAILABLE: &str = "The selected folder could not be verified.";
static READS: Semaphore = Semaphore::const_new(8);

fn path_parameter(query: &str) -> Option<String> {
    let raw = query.strip_prefix("path=")?.as_bytes();
    if raw.is_empty() || raw.len() > MAX_ENCODED_BYTES {
        return None;
    }
    // The released form uses encodeURIComponent. Decode exactly once and
    // preserve UTF-8 strictly: lossy decoding could match another spelling.
    let mut bytes = Vec::with_capacity(raw.len().min(MAX_PATH_BYTES));
    let mut input = raw.iter().copied();
    while let Some(byte) = input.next() {
        let number = |c: u8| char::from(c).to_digit(16).map(|v| v as u8);
        bytes.push(match byte {
            b'%' => (number(input.next()?)? << 4) | number(input.next()?)?,
            b'&' | b'=' | b'+' => return None,
            ch => ch,
        });
        if bytes.len() > MAX_PATH_BYTES {
            return None;
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    if path.chars().any(char::is_control)
        || path
            .strip_prefix('/')?
            .split('/')
            .any(|part| matches!(part, "" | "." | ".." | ".git") || part.len() > 255)
        || relai_rust::workspace_root(&path, "Project source").is_err()
    {
        return None;
    }
    Some(path)
}

fn unavailable(status: StatusCode) -> Response {
    // Absence of the booleans is deliberate. Unverified isn't "not found",
    // and genericPathStatus should not tell the user to clone on a refusal.
    locked_response(status, UNAVAILABLE)
}

pub(super) async fn get(events: Option<&Arc<Events>>, query: Option<&str>) -> Response {
    let Some(path) = query.and_then(path_parameter) else {
        return unavailable(StatusCode::BAD_REQUEST);
    };
    let Some(events) = events.cloned() else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    if !events.has_configured_project_source(&path) {
        return unavailable(StatusCode::FORBIDDEN);
    }
    let Ok(permit) = READS.try_acquire() else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if !events.has_configured_project_source(&path) {
            return None;
        }
        let status = probe(&path)?;
        events
            .has_configured_project_source(&path)
            .then(|| status.reply(&path))
    });
    match tokio::time::timeout(Duration::from_secs(1), worker).await {
        Ok(Ok(Some(reply))) => Json(reply).into_response(),
        _ => unavailable(StatusCode::SERVICE_UNAVAILABLE),
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Observation {
    Missing,
    NotDirectory,
    Folder { has_git_marker: bool },
}

impl Observation {
    fn reply(self, path: &str) -> Value {
        let finding = match self {
            Self::Missing => Some(("path_not_found", "The selected folder does not exist.")),
            Self::NotDirectory => Some((
                "path_not_directory",
                "The selected path is not a directory.",
            )),
            Self::Folder { .. } => None,
        };
        let findings: Vec<_> = finding
            .into_iter()
            .map(|(code, message)| json!({"severity":"error","code":code,"message":message}))
            .collect();
        json!({
            "ok": findings.is_empty(),
            "path": path,
            "exists": self != Self::Missing,
            "isDirectory": matches!(self, Self::Folder { .. }),
            "isGit": self == Self::Folder { has_git_marker: true },
            "findings": findings,
        })
    }
}

fn probe(path: &str) -> Option<Observation> {
    // Metadata only. O_PATH neither opens file contents nor triggers a
    // device/FIFO handler. There is no legacy syscall or symlink fallback.
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let fixed_path = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    let root = || fs::openat2(fs::CWD, path, flags, Mode::empty(), fixed_path);
    let handle = match root() {
        Ok(fd) => fd,
        Err(Errno::NOENT | Errno::NOTDIR) => return Some(Observation::Missing),
        Err(_) => return None,
    };
    let stat = fs::fstat(&handle).ok()?;
    let result = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => {
            let marker = fs::openat2(
                &handle,
                ".git",
                flags,
                Mode::empty(),
                fixed_path | ResolveFlags::BENEATH | ResolveFlags::NO_XDEV,
            );
            let has_git_marker = match marker {
                Ok(fd) => match FileType::from_raw_mode(fs::fstat(fd).ok()?.st_mode) {
                    FileType::Directory | FileType::RegularFile => true,
                    _ => return None,
                },
                Err(Errno::NOENT) => false,
                Err(_) => return None,
            };
            Observation::Folder { has_git_marker }
        }
        FileType::RegularFile => Observation::NotDirectory,
        _ => return None,
    };
    // Don't describe a newly substituted root using the pinned object's status.
    let now = fs::fstat(root().ok()?).ok()?;
    (stat.st_dev == now.st_dev && stat.st_ino == now.st_ino && stat.st_mode == now.st_mode)
        .then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_is_one_exact_absolute_path() {
        assert_eq!(
            path_parameter("path=%2Ftmp%2Fname%20%2B%25"),
            Some("/tmp/name +%".into())
        );
        assert_eq!(path_parameter("path=/tmp/%E2%98%83"), Some("/tmp/☃".into()));
        assert_eq!(
            path_parameter("path=/tmp/%252e%252e"),
            Some("/tmp/%2e%2e".into())
        );
        for query in [
            "",
            "path=",
            "path=%2F",
            "path=/tmp",
            "path=/tmp/.",
            "path=/tmp/%2e%2e/x",
            "path=/tmp//x",
            "path=/tmp/x/.git",
            "path=/tmp/a&path=/tmp/b",
            "path=/tmp/a&workspace=Rel",
            "path=/tmp/%FF",
            "path=/tmp/%",
            "path=/tmp/%00",
            "path=relative",
            "workspace=Rel",
        ] {
            assert_eq!(path_parameter(query), None, "{query}");
        }
        assert!(path_parameter(&format!("path=/tmp/{}", "%61".repeat(MAX_PATH_BYTES))).is_none());
    }

    #[test]
    fn exact_path_metadata_and_redirect_refusal() {
        use std::{fs, os::unix::fs::symlink};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_str().unwrap();
        assert_eq!(
            probe(path),
            Some(Observation::Folder {
                has_git_marker: false
            })
        );
        assert_eq!(
            probe(&format!("{path}/missing")),
            Some(Observation::Missing)
        );
        let file = format!("{path}/file");
        fs::write(&file, "unread by this lane").unwrap();
        assert_eq!(probe(&file), Some(Observation::NotDirectory));
        let git = format!("{path}/.git");
        fs::write(&git, "gitdir: this pointer is not followed").unwrap();
        assert_eq!(
            probe(path),
            Some(Observation::Folder {
                has_git_marker: true
            })
        );
        fs::remove_file(&git).unwrap();
        symlink(&file, &git).unwrap();
        assert_eq!(probe(path), None);
        symlink(path, format!("{path}/alias")).unwrap();
        assert_eq!(probe(&format!("{path}/alias/file")), None);
    }
}
