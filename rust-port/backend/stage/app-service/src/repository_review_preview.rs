//! Dashboard display facts derived exclusively from a sealed synthetic Git review.
//! No workspace, path, code, executable, revision, profile, or command inputs.
//! Schema 1 handoff: one fixed LF-terminated preset in, one bounded JSON line
//! out. An index patch view still reports both index and working-tree status
//! counts. These are within the named observation, not a repository total.
//! A missing excluded-path count is unknown, not zero; unavailable has no facts.
use crate::git_fixture::{ReviewCase, observe_review};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_REQUEST_BYTES: usize = 32;
const MAX_PATHS: usize = 64;
const MAX_PATH_BYTES: usize = 240;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Preset {
    Clean,
    Working,
    Staged,
    Task,
    Operation,
    Partial,
    IncompleteInventory,
    Unavailable,
}
impl Preset {
    pub fn from_request(request: &[u8]) -> Option<Self> {
        Some(match request {
            b"clean\n" => Self::Clean,
            b"working\n" => Self::Working,
            b"staged\n" => Self::Staged,
            b"task\n" => Self::Task,
            b"operation\n" => Self::Operation,
            b"partial\n" => Self::Partial,
            b"incomplete-inventory\n" => Self::IncompleteInventory,
            b"unavailable\n" => Self::Unavailable,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Working => "working",
            Self::Staged => "staged",
            Self::Task => "task",
            Self::Operation => "operation",
            Self::Partial => "partial",
            Self::IncompleteInventory => "incomplete-inventory",
            Self::Unavailable => "unavailable",
        }
    }
    fn case(self) -> ReviewCase {
        match self {
            Self::Clean => ReviewCase::Clean,
            Self::Working => ReviewCase::Workspace,
            Self::Staged => ReviewCase::Staged,
            Self::Task => ReviewCase::Task,
            Self::Operation => ReviewCase::Operation,
            Self::Partial => ReviewCase::PrefixLimit,
            Self::IncompleteInventory => ReviewCase::InventoryLimit,
            Self::Unavailable => ReviewCase::OutputLimit,
        }
    }
    fn scope(self) -> &'static str {
        match self {
            Self::Operation => "operation",
            Self::Task | Self::IncompleteInventory => "task",
            _ => "workspace",
        }
    }
}

fn flag(row: &Value, name: &str) -> Option<bool> {
    row.get(name)?.as_bool()
}
fn text<'a>(row: &'a Value, name: &str) -> Option<&'a str> {
    row.get(name)?.as_str()
}

fn identity(value: &Value) -> Option<&str> {
    value.as_str().filter(|path| {
        !path.is_empty()
            && path.len() <= MAX_PATH_BYTES
            && !path.contains(['\\', ':'])
            && !path.chars().any(char::is_control)
            && !path
                .strip_suffix('/')
                .unwrap_or(path)
                .split('/')
                .any(|part| {
                    part.is_empty()
                        || matches!(part, "." | "..")
                        || part.eq_ignore_ascii_case(".git")
                })
    })
}
fn path_set(value: &Value) -> Option<BTreeSet<&str>> {
    let array = value.as_array().filter(|rows| rows.len() <= MAX_PATHS)?;
    let mut result = BTreeSet::new();
    for value in array {
        if !result.insert(identity(value)?) {
            return None;
        }
    }
    Some(result)
}
fn changed(code: &str) -> Option<bool> {
    Some(match code {
        " " => false,
        "A" | "D" | "M" | "R" | "C" | "T" | "U" => true,
        _ => return None,
    })
}

#[derive(Default)]
struct Counts {
    index: usize,
    worktree: usize,
    both: usize,
    untracked: usize,
}
fn counts(rows: &Value, mut paths: BTreeSet<&str>) -> Option<Counts> {
    let rows = rows.as_array().filter(|rows| rows.len() == paths.len())?;
    let mut result = Counts::default();
    for row in rows {
        let path = identity(row.get("path")?)?;
        if !paths.remove(path) {
            return None;
        }
        let index = text(row, "indexStatus")?;
        let worktree = text(row, "worktreeStatus")?;
        if flag(row, "untracked")? {
            if index != "?" || worktree != "?" {
                return None;
            }
            result.untracked += 1;
        } else {
            let index = changed(index)?;
            let worktree = changed(worktree)?;
            if !index && !worktree {
                return None;
            }
            result.index += usize::from(index);
            result.worktree += usize::from(worktree);
            result.both += usize::from(index && worktree);
        }
    }
    Some(result)
}

fn compact(preset: Preset, row: &Value) -> Option<Value> {
    let scope = preset.scope();
    let staged = preset == Preset::Staged;
    if !flag(row, "ok")?
        || row["exitCode"].as_i64()? != 0
        || flag(row, "staged")? != staged
        || flag(row, "sensitiveValuesReturned")?
        || text(row, "workspace")? != "fixture"
        || text(row, "branch")? != "main"
        || text(row, "reviewScope")? != scope
        || text(row, "reviewedScope")? != scope
        || preset == Preset::Unavailable
    {
        return None;
    }

    let paths = path_set(row.get("reviewedFiles")?)?;
    if (preset == Preset::Clean) != paths.is_empty() {
        return None;
    }
    let changes = counts(row.get("statusEntries")?, paths.clone())?;
    let exclusions = match (
        flag(row, "excludedWorkspaceFilesComplete")?,
        row.get("excludedWorkspaceFiles"),
    ) {
        (true, Some(value)) => {
            let excluded = path_set(value)?;
            if !excluded.is_disjoint(&paths) {
                return None;
            }
            Some(excluded.len())
        }
        (false, None) => None,
        _ => return None,
    };
    let scope_uncertain = row
        .get("scopeUncertain")
        .map_or(Some(false), Value::as_bool)?;
    let mixed = if scope != "workspace" {
        if text(row, "scopeGranularity")? != "path" {
            return None;
        }
        let mixed = path_set(row.get("mixedOwnershipPaths")?)?;
        if !mixed.is_subset(&paths) {
            return None;
        }
        mixed.len()
    } else {
        if scope_uncertain
            || row.get("scopeGranularity").is_some()
            || row.get("mixedOwnershipPaths").is_some()
        {
            return None;
        }
        0
    };
    let truncated = flag(row, "diffTruncated")?;
    let omitted = flag(row, "untrackedReadOmitted")?;
    let partial = truncated || omitted || exclusions.is_none() || scope_uncertain;
    if preset == Preset::Clean && (partial || exclusions != Some(0)) {
        return None;
    }
    Some(json!({
        "schema":1,
        "state":"ready",
        "fixtureOnly":true,
        "preset":preset.name(),
        "branch":"main",
        "view":if staged {"index"} else {"workingTree"},
        "scope":scope,
        "status":if paths.is_empty() {"clean"} else {"changed"},
        "scopeGranularity":if scope == "workspace" {"workspace"} else {"path"},
        "counts":{
            "listedChanges":paths.len(),
            "index":changes.index,
            "workingTree":changes.worktree,
            "bothIndexAndWorkingTree":changes.both,
            "untracked":changes.untracked,
        },
        "evidence":{
            "partial":partial,
            "diffTruncated":truncated,
            "untrackedReadOmitted":omitted,
            "excludedPathCount":exclusions,
            "exclusionsComplete":exclusions.is_some(),
            "mixedOwnershipPathCount":mixed,
            "scopeUncertain":scope_uncertain,
        },
        "rawDiffReturned":false,
        "fileNamesReturned":false,
        "sensitiveValuesReturned":false,
        "completeRepositorySnapshot":false,
        "readOnly":true,
    }))
}

/// Run the already isolated status/diff fixture and expose only compact facts.
/// Never expose the source diff, private filenames, child stderr or a plausible
/// zero count when setup, observation, output validation or cleanup fails.
pub fn observe(preset: Preset) -> Value {
    observe_review(preset.case())
        .ok()
        .and_then(|row| compact(preset, &row))
        .unwrap_or_else(|| {
            json!({"schema":1,"state":"unavailable","fixtureOnly":true,
                "preset":preset.name(),"reason":"observationUnavailable"})
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Value {
        json!({"ok":true,"exitCode":0,"workspace":"fixture","staged":false,"branch":"main",
            "reviewScope":"workspace","reviewedScope":"workspace","reviewedFiles":["n.txt","new.txt"],
            "statusEntries":[{"path":"n.txt","indexStatus":"A","worktreeStatus":"M","untracked":false},
                {"path":"new.txt","indexStatus":"?","worktreeStatus":"?","untracked":true}],
            "excludedWorkspaceFilesComplete":true,"excludedWorkspaceFiles":[],
            "sensitiveValuesReturned":false,"diff":"PATCH_DO_NOT_EXPOSE","diffTruncated":false,"untrackedReadOmitted":false})
    }

    #[test]
    fn overlap_and_untracked_are_not_double_counted_or_leaked() {
        let receipt = compact(Preset::Working, &base()).unwrap();
        assert_eq!(
            receipt["counts"],
            json!({"listedChanges":2,"index":1,"workingTree":1,
            "bothIndexAndWorkingTree":1,"untracked":1})
        );
        assert_eq!(receipt["evidence"]["excludedPathCount"], 0);
        assert!(!receipt.to_string().contains("PATCH_DO_NOT_EXPOSE"));
        assert!(!receipt.to_string().contains("n.txt"));
    }

    #[test]
    fn a_clean_label_requires_empty_known_exclusions_and_complete_evidence() {
        let mut clean = base();
        clean["reviewedFiles"] = json!([]);
        clean["statusEntries"] = json!([]);
        assert_eq!(compact(Preset::Clean, &clean).unwrap()["status"], "clean");
        clean["diffTruncated"] = json!(true);
        assert!(compact(Preset::Clean, &clean).is_none());
        clean["diffTruncated"] = json!(false);
        clean["excludedWorkspaceFiles"] = json!(["unobserved/"]);
        assert!(compact(Preset::Clean, &clean).is_none());
    }

    #[test]
    fn reports_missing_inventory_as_unknown_and_refuses_contradictory_facts() {
        let mut incomplete = base();
        incomplete["excludedWorkspaceFilesComplete"] = json!(false);
        assert!(compact(Preset::Working, &incomplete).is_none());
        incomplete
            .as_object_mut()
            .unwrap()
            .remove("excludedWorkspaceFiles");
        let receipt = compact(Preset::Working, &incomplete).unwrap();
        assert!(receipt["evidence"]["excludedPathCount"].is_null());
        assert_eq!(receipt["evidence"]["partial"], true);
        for (key, value) in [
            ("sensitiveValuesReturned", json!(true)),
            ("branch", json!("foreign")),
            ("reviewedFiles", json!(["n.txt", "n.txt"])),
            ("reviewScope", json!("operation")),
            ("staged", json!(true)),
            ("excludedWorkspaceFilesComplete", json!(true)),
        ] {
            let mut contradictory = incomplete.clone();
            contradictory[key] = value;
            assert!(compact(Preset::Working, &contradictory).is_none(), "{key}");
        }
        let mut bad_status = base();
        bad_status["statusEntries"][1]["indexStatus"] = json!("A");
        assert!(compact(Preset::Working, &bad_status).is_none());
    }
}
