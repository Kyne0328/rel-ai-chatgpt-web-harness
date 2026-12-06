//! Planning for bounded, read-only Git bookkeeping. This module never starts a process.
use std::{collections::HashSet, fs, io, path::Path, time::Duration};

pub const INTERNAL_STATUS_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const EXACT_BATCH_SIZE: usize = 100;
const MAX_PATHS: usize = 200;

#[derive(Clone, Copy, Debug, Default)]
pub enum Porcelain {
    #[default]
    V1,
    V2,
}

#[derive(Debug, Default)]
pub struct Options<'a> {
    pub branch: Option<bool>,
    pub version: Porcelain,
    pub paths: Option<&'a [String]>,
    pub timeout_ms: Option<u64>,
    pub max_output_bytes: Option<usize>,
}

#[derive(Debug)]
pub struct Plan {
    pub args: Vec<String>,
    pub timeout: Duration,
    pub max_output_bytes: usize,
}

fn drive_prefix(path: &str) -> bool {
    let b = path.as_bytes();
    matches!(b, [first, b':', ..] if first.is_ascii_alphabetic())
}

pub fn literal_paths(root: &Path, paths: &[String]) -> io::Result<Vec<String>> {
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(io::Error::other(
            "Exact Git observation requires 1–200 file paths.",
        ));
    }
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for file in paths {
        let normalized = file.replace('\\', "/");
        if normalized.contains('\0')
            || drive_prefix(&normalized)
            || normalized.split('/').any(|part| {
                part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
            })
        {
            return Err(io::Error::other(
                "Exact Git observation requires repository-relative file paths.",
            ));
        }
        // A Git symlink may itself be observed, but no parent may redirect
        // metadata lookups outside the configured worktree.
        let mut parent = root.to_path_buf();
        let mut parts = normalized.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            parent.push(part);
            match fs::symlink_metadata(&parent) {
                Ok(metadata) if metadata.is_dir() => (),
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(io::Error::other(
                        "Exact Git observation refuses symbolic link parent paths.",
                    ));
                }
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error),
            }
        }
        match fs::symlink_metadata(root.join(&normalized)) {
            Ok(metadata) if metadata.is_dir() => {
                return Err(io::Error::other(
                    "Exact Git observation refuses directory paths.",
                ));
            }
            Err(error)
                if !matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(error);
            }
            _ => (),
        }
        if seen.insert(normalized.clone()) {
            files.push(normalized);
        }
    }
    Ok(files)
}

pub fn plan(root: &Path, options: Options<'_>) -> io::Result<Plan> {
    let files = options.paths.map(|p| literal_paths(root, p)).transpose()?;
    let mut args: Vec<String> = [
        "--no-optional-locks",
        "status",
        match options.version {
            Porcelain::V1 => "--porcelain=v1",
            Porcelain::V2 => "--porcelain=v2",
        },
        "-z",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if options.branch != Some(false) {
        args.push("--branch".into());
    }
    args.push(
        if files.is_some() {
            "--untracked-files=all"
        } else {
            "--untracked-files=normal"
        }
        .into(),
    );
    if let Some(files) = files {
        args.push("--".into());
        args.extend(files.into_iter().map(|file| format!(":(literal){file}")));
    }
    Ok(Plan {
        args,
        timeout: Duration::from_millis(options.timeout_ms.unwrap_or(1500).clamp(1, 5000)),
        max_output_bytes: options
            .max_output_bytes
            .unwrap_or(if options.paths.is_some() {
                INTERNAL_STATUS_MAX_BYTES
            } else {
                512 * 1024
            })
            .min(INTERNAL_STATUS_MAX_BYTES),
    })
}

/// Aggregate only complete, NUL-terminated batches; never expose partial status.
#[derive(Debug, Default)]
pub struct ExactOutput {
    bytes: Vec<u8>,
    failure: Option<&'static str>,
}

impl ExactOutput {
    pub fn append_complete(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(reason) = self.failure {
            return Err(io::Error::other(reason));
        }
        let failure = if bytes.len() > INTERNAL_STATUS_MAX_BYTES - self.bytes.len() {
            Some("Exact Git observation exceeded its output budget.")
        } else if !bytes.is_empty() && bytes.last() != Some(&0) {
            Some("Exact Git observation did not settle with complete output.")
        } else {
            None
        };
        if let Some(reason) = failure {
            self.failure = Some(reason);
            return Err(io::Error::other(reason));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    pub fn into_bytes(self) -> io::Result<Vec<u8>> {
        match self.failure {
            Some(reason) => Err(io::Error::other(reason)),
            None => Ok(self.bytes),
        }
    }
}

/// Release 1.3.0's workspaceGitStatus receipt when no session baseline, task
/// or claims were supplied. This function never consults persisted state and
/// must not be used in place of task-aware classification. Snapshot evidence
/// that did not settle is reported as a failure, never as a clean worktree.
pub fn status_without_session(
    workspace: &str,
    observation: Result<&crate::git_status::GitStatus, &str>,
    max_display_bytes: usize,
) -> serde_json::Value {
    status_with_ownership(
        workspace,
        observation,
        max_display_bytes,
        Ownership::default(),
    )
}

/// Inputs projected by a trusted, task-matched store. Never deserialize these
/// from a client or treat a display owner / touched row as mutation authority.
#[derive(Default)]
pub(crate) struct Ownership<'a> {
    pub baseline: Option<&'a [&'a str]>,
    pub claimed: &'a [&'a str],
    pub conflicting: &'a [&'a str],
    // None = workspace view. Some = exact task's durable, already-filtered
    // touches in ledger order; entries may overlap baseline/conflicting paths.
    pub task_touched: Option<&'a [&'a str]>,
}

pub(crate) fn status_with_ownership(
    workspace: &str,
    observation: Result<&crate::git_status::GitStatus, &str>,
    max_display_bytes: usize,
    evidence: Ownership<'_>,
) -> serde_json::Value {
    use crate::git_status::GitStatus;
    use serde_json::json;
    fn truncate(text: &str, max: usize, label: &str) -> String {
        if text.len() <= max {
            return text.to_owned();
        }
        let prefix = String::from_utf8_lossy(&text.as_bytes()[..max]);
        format!(
            "{}\n[rel-ai-mcp {label} truncated at {max} bytes]",
            prefix.trim_end_matches('\u{fffd}')
        )
    }
    let limit = max_display_bytes.clamp(1000, 5 * 1024 * 1024);
    let empty = GitStatus::default();
    let (status, error) = match observation {
        Ok(parsed) => (parsed, None),
        Err(message) => (&empty, Some(message)),
    };
    let mut parsed = status.as_json();
    let mut entries = std::mem::take(
        parsed["entries"]
            .as_array_mut()
            .expect("GitStatus::as_json entries"),
    );
    let mut seen = HashSet::new();
    let mut changed = Vec::new();
    let mut untracked = Vec::new();
    let baseline: HashSet<_> = evidence
        .baseline
        .unwrap_or_default()
        .iter()
        .copied()
        .collect();
    let baseline_dirs: HashSet<_> = baseline
        .iter()
        .copied()
        .filter(|p| p.ends_with('/'))
        .collect();
    let claimed: HashSet<_> = evidence.claimed.iter().copied().collect();
    let conflicting: HashSet<_> = evidence.conflicting.iter().copied().collect();
    let mut session_changed = Vec::new();
    let mut baseline_changed = Vec::new();
    let mut untracked_session = Vec::new();
    let mut untracked_baseline = Vec::new();
    for (entry, dto) in status.entries.iter().zip(&mut entries) {
        let path = entry.path.as_str();
        let opaque = dto["opaqueDirectory"] == true;
        let owner = if opaque {
            "unknown"
        } else if baseline.contains(path) {
            "baseline"
        } else if conflicting.contains(path) {
            "unknown"
        } else if claimed.contains(path) {
            "session"
        } else if evidence.baseline.is_some() {
            if path
                .match_indices('/')
                .any(|(i, _)| baseline_dirs.contains(&path[..=i]))
            {
                "baseline"
            } else {
                "session"
            }
        } else {
            "unknown"
        };
        dto["owner"] = json!(owner);
        let is_untracked = dto["untracked"] == true;
        if is_untracked {
            untracked.push(path);
        }
        match owner {
            "baseline" => {
                baseline_changed.push(path);
                if is_untracked {
                    untracked_baseline.push(path);
                }
            }
            "session" => {
                session_changed.push(path);
                if is_untracked {
                    untracked_session.push(path);
                }
            }
            _ => (),
        }
        for p in entry.affected_paths() {
            if seen.insert(p) {
                changed.push(p);
            }
        }
    }
    if let Some(touched) = evidence.task_touched {
        session_changed = touched
            .iter()
            .copied()
            .filter(|p| seen.contains(*p))
            .collect();
        let scoped: HashSet<_> = session_changed.iter().copied().collect();
        untracked_session.retain(|p| scoped.contains(p));
    }
    let mut dto = json!({
        "ok":error.is_none(), "workspace":workspace,
        "branch":parsed["branch"], "aheadBehind":parsed["aheadBehind"], "unborn":status.unborn,
        "status":truncate(&status.format_lines(), limit, "git status"),
        "changedFiles":changed, "untrackedFiles":untracked,
        "sessionChangedFiles":session_changed, "baselineChangedFiles":baseline_changed,
        "untrackedSessionFiles":untracked_session, "untrackedBaselineFiles":untracked_baseline
    });
    if evidence.baseline.is_some() {
        dto["baselineSource"] = json!("session");
    }
    dto["statusEntries"] = serde_json::Value::Array(entries);
    if let Some(head) = &status.head {
        dto["repositoryHead"] = json!(head);
    }
    if let Some(message) = error {
        dto["stderr"] = json!(truncate(message, limit, "git status stderr"));
    }
    dto
}

/// Compact release connector projection. Select keys explicitly; do not leak
/// raw per-entry metadata, object IDs, or fields added by future producers.
pub fn compact_repository_status(
    dto: &serde_json::Value,
    include_workspace: bool,
) -> serde_json::Value {
    let mut compact = serde_json::Map::new();
    for key in [
        "ok",
        "workspace",
        "branch",
        "aheadBehind",
        "unborn",
        "status",
        "changedFiles",
        "untrackedFiles",
        "sessionChangedFiles",
        "baselineChangedFiles",
        "untrackedSessionFiles",
        "untrackedBaselineFiles",
        "baselineSource",
        "stderr",
    ] {
        if key == "workspace" && !include_workspace {
            continue;
        }
        if let Some(value) = dto.get(key)
            && !value.is_null()
            && !value.as_array().is_some_and(Vec::is_empty)
        {
            compact.insert(key.into(), value.clone());
        }
    }
    serde_json::Value::Object(compact)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_preserves_preexisting_changes_and_limited_task_touches() {
        let status = crate::git_status::parse("## main\0R  dest\0old\0?? folder/new\0?? folder/owned\0?? folder/conflict\0?? folder2/no\0?? opaque/\0").unwrap();
        let evidence = Ownership {
            baseline: Some(&["old", "folder/"]),
            claimed: &["folder/owned", "folder/conflict"],
            conflicting: &["folder/conflict"],
            task_touched: Some(&["old", "folder/conflict", "missing", "opaque/"]),
        };
        let dto = status_with_ownership("fixture", Ok(&status), 1000, evidence);
        assert_eq!(
            dto["baselineChangedFiles"],
            serde_json::json!(["folder/new"])
        );
        assert_eq!(
            dto["sessionChangedFiles"],
            serde_json::json!(["old", "folder/conflict"])
        );
        let owners: Vec<_> = dto["statusEntries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["owner"].as_str().unwrap())
            .collect();
        assert_eq!(
            owners,
            [
                "session", "baseline", "session", "unknown", "session", "unknown"
            ]
        );
        assert_eq!(dto["untrackedSessionFiles"], serde_json::json!([]));
        assert!(
            !dto["changedFiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "opaque/")
        );
        assert_eq!(
            compact_repository_status(&dto, true)["workspace"],
            "fixture"
        );
    }

    #[test]
    fn exact_output_enforces_shared_budget_and_rejects_partial_records() {
        let mut output = ExactOutput::default();
        output.append_complete(b"?? first\0").unwrap();
        output.append_complete(b"").unwrap();
        output.append_complete(b"?? second\0").unwrap();
        assert_eq!(output.into_bytes().unwrap(), b"?? first\0?? second\0");
        let mut partial = ExactOutput::default();
        partial.append_complete(b"?? first\0").unwrap();
        assert!(partial.append_complete(b"?? partial").is_err());
        assert!(partial.append_complete(b"?? second\0").is_err());
        assert!(partial.into_bytes().is_err());
        let mut full = ExactOutput::default();
        full.append_complete(&vec![0; INTERNAL_STATUS_MAX_BYTES])
            .unwrap();
        assert!(full.append_complete(b"?? day\0").is_err());
        assert!(full.into_bytes().is_err());
    }
}
