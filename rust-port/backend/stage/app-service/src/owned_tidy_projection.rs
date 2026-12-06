//! Pure owner-local tidy candidate projection. Not an MCP tool or authority
//! producer. A future independent custodian must authorize exact workspace,
//! task, paths and snapshot, resolve path identity and policy, and supply
//! verified observations. Fields are internal, never deserialized from MCP.
#![allow(dead_code)] // Until a separate producer and custodian are integrated.

use std::collections::{BTreeMap, BTreeSet};

const PLAN_TTL_MS: u64 = 15 * 60 * 1000;
const DEFAULT_CANDIDATES: usize = 50;
const MAX_CANDIDATES: usize = 100;
const MAX_FACTS: usize = 1024;
const MAX_PATH_BYTES: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scope<'a> {
    pub(crate) owner: [u8; 32],
    pub(crate) workspace: &'a str,
    // Identity of the actual workspace, not just a reusable alias.
    pub(crate) workspace_instance: [u8; 32],
    pub(crate) task: &'a str,
    // One attested snapshot identifier across baseline, status and claims.
    pub(crate) snapshot: [u8; 32],
}

impl std::fmt::Debug for Scope<'_> {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("Scope").finish_non_exhaustive()
    }
}

pub(crate) struct Admission<'a> {
    pub(crate) scope: Scope<'a>,
    pub(crate) paths: &'a [&'a str],
    pub(crate) valid_until_ms: u64,
}

pub(crate) struct Observation<'a> {
    pub(crate) scope: Scope<'a>,
    pub(crate) observed_ms: u64,
    pub(crate) valid_until_ms: u64,
    pub(crate) verified_baseline: bool,
    pub(crate) verified_status: bool,
    pub(crate) verified_claims: bool,
    // In verified status traversal order; the projection never sorts this.
    pub(crate) facts: &'a [Fact<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Baseline {
    Absent,
    Preexisting,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Untracked,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    Exclusive,
    Conflicting,
    None,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedFile {
    pub(crate) sha256: [u8; 32],
    pub(crate) size_bytes: u64,
    pub(crate) modified_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Current {
    VerifiedRegular(VerifiedFile),
    Missing,
    NotRegular,
    Unverified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fact<'a> {
    pub(crate) path: &'a str,
    pub(crate) baseline: Baseline,
    pub(crate) status: Status,
    pub(crate) claim: Claim,
    pub(crate) current: Current,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Candidate<'a> {
    pub(crate) path: &'a str,
    pub(crate) file: VerifiedFile,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    Missing,
    NotRegular,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Projection<'a> {
    scope: Scope<'a>,
    pub(crate) created_ms: u64,
    pub(crate) expires_ms: u64,
    pub(crate) candidates: Vec<Candidate<'a>>,
    pub(crate) skipped: Vec<(&'a str, Skip)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Withheld {
    Scope,
    Bounds,
    Evidence,
    Expired,
}

fn sane_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.trim() == id && !id.chars().any(char::is_control)
}

fn sane_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
}

/// Inputs must already be authenticated by a separate custodian. Matching
/// IDs here only prevent mixing evidence; matching values are not approval.
pub(crate) fn project<'a>(
    request_scope: Scope<'a>,
    admission: &Admission<'a>,
    observation: &Observation<'a>,
    max_candidates: Option<usize>,
    now_ms: u64,
) -> Result<Projection<'a>, Withheld> {
    if ![request_scope, admission.scope, observation.scope]
        .iter()
        .all(|scope| sane_id(scope.workspace) && sane_id(scope.task))
        || request_scope != admission.scope
        || admission.scope != observation.scope
    {
        return Err(Withheld::Scope);
    }
    if admission.paths.len() > MAX_FACTS || observation.facts.len() > MAX_FACTS {
        return Err(Withheld::Bounds);
    }
    if !observation.verified_baseline
        || !observation.verified_status
        || !observation.verified_claims
    {
        return Err(Withheld::Evidence);
    }
    let expires_ms = now_ms
        .checked_add(PLAN_TTL_MS)
        .ok_or(Withheld::Expired)?
        .min(admission.valid_until_ms)
        .min(observation.valid_until_ms);
    if expires_ms <= now_ms || observation.observed_ms > now_ms {
        return Err(Withheld::Expired);
    }
    let mut approved = BTreeSet::new();
    for &path in admission.paths {
        if !sane_path(path) || !approved.insert(path) {
            return Err(Withheld::Scope);
        }
    }
    let mut seen = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut skipped = Vec::new();
    let limit = max_candidates
        .unwrap_or(DEFAULT_CANDIDATES)
        .clamp(1, MAX_CANDIDATES);
    for fact in observation.facts {
        if !sane_path(fact.path) || !approved.contains(fact.path) {
            return Err(Withheld::Scope);
        }
        if let Some(previous) = seen.insert(fact.path, fact) {
            // Stock commonly observes the same file in broad then exact
            // status. Identical rows dedupe, conflicting facts fail closed.
            if previous != fact {
                return Err(Withheld::Evidence);
            }
            continue;
        }
        if fact.baseline == Baseline::Unknown
            || fact.status == Status::Unknown
            || fact.claim == Claim::Unknown
        {
            return Err(Withheld::Evidence);
        }
        if fact.baseline != Baseline::Absent
            || fact.status != Status::Untracked
            || fact.claim != Claim::Exclusive
            || candidates.len() + skipped.len() == limit
        {
            continue;
        }
        // In stock, skipped eligible paths still consume the scan limit.
        match fact.current {
            Current::VerifiedRegular(file) => candidates.push(Candidate {
                path: fact.path,
                file,
            }),
            Current::Missing => skipped.push((fact.path, Skip::Missing)),
            Current::NotRegular => skipped.push((fact.path, Skip::NotRegular)),
            Current::Unverified => return Err(Withheld::Evidence),
        }
    }
    if approved.len() != seen.len() {
        return Err(Withheld::Evidence);
    }
    Ok(Projection {
        scope: admission.scope,
        created_ms: now_ms,
        expires_ms,
        candidates,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Scope<'static> = Scope {
        owner: [1; 32],
        workspace: "ws",
        workspace_instance: [2; 32],
        task: "task",
        snapshot: [3; 32],
    };
    const FILE: VerifiedFile = VerifiedFile {
        sha256: [4; 32],
        size_bytes: 5,
        modified_ms: 6,
    };

    fn untracked(path: &str) -> Fact<'_> {
        Fact {
            path,
            baseline: Baseline::Absent,
            status: Status::Untracked,
            claim: Claim::Exclusive,
            current: Current::VerifiedRegular(FILE),
        }
    }

    fn admission<'a>(paths: &'a [&'a str]) -> Admission<'a> {
        Admission {
            scope: BASE,
            paths,
            valid_until_ms: u64::MAX,
        }
    }

    fn observe<'a>(facts: &'a [Fact<'a>]) -> Observation<'a> {
        Observation {
            scope: BASE,
            facts,
            observed_ms: 100,
            valid_until_ms: u64::MAX,
            verified_baseline: true,
            verified_status: true,
            verified_claims: true,
        }
    }

    #[test]
    fn stock_intersection_order_duplicates_and_skips() {
        let paths = [
            "baseline.txt",
            "later.txt",
            "conflict.txt",
            "gone.txt",
            "unowned.txt",
            "tracked.txt",
            "first.txt",
            "not-regular.txt",
        ];
        let gone = Fact {
            current: Current::Missing,
            ..untracked("gone.txt")
        };
        let rows = [
            Fact {
                baseline: Baseline::Preexisting,
                ..untracked("baseline.txt")
            },
            untracked("first.txt"),
            Fact {
                claim: Claim::Conflicting,
                ..untracked("conflict.txt")
            },
            gone,
            untracked("first.txt"),
            gone,
            Fact {
                claim: Claim::None,
                ..untracked("unowned.txt")
            },
            Fact {
                status: Status::Other,
                ..untracked("tracked.txt")
            },
            Fact {
                current: Current::NotRegular,
                ..untracked("not-regular.txt")
            },
            untracked("later.txt"),
        ];
        let a = admission(&paths);
        let o = observe(&rows);
        let plan = project(BASE, &a, &o, Some(3), 100).unwrap();
        assert_eq!(
            plan.candidates,
            vec![Candidate {
                path: "first.txt",
                file: FILE
            }]
        );
        assert_eq!(
            plan.skipped,
            vec![
                ("gone.txt", Skip::Missing),
                ("not-regular.txt", Skip::NotRegular)
            ]
        );
        let plan = project(BASE, &a, &o, None, 100).unwrap();
        assert_eq!(plan.candidates[1].path, "later.txt");
    }

    #[test]
    fn mismatched_owner_workspace_instance_task_snapshot_or_paths_refuse() {
        let a = admission(&["yes.txt"]);
        let rows = [untracked("yes.txt")];
        let o = observe(&rows);
        for scope in [
            Scope {
                owner: [8; 32],
                ..BASE
            },
            Scope {
                workspace: "other",
                ..BASE
            },
            Scope {
                workspace_instance: [8; 32],
                ..BASE
            },
            Scope {
                task: "other",
                ..BASE
            },
            Scope {
                snapshot: [8; 32],
                ..BASE
            },
        ] {
            assert_eq!(project(scope, &a, &o, None, 100), Err(Withheld::Scope));
            assert_eq!(
                project(BASE, &a, &Observation { scope, ..o }, None, 100),
                Err(Withheld::Scope)
            );
        }
        for path in [
            "other.txt",
            "YES.txt",
            "../yes.txt",
            "/yes.txt",
            ".GIT/index",
            "d//yes.txt",
            "C:yes.txt",
        ] {
            assert_eq!(
                project(BASE, &a, &observe(&[untracked(path)]), None, 100),
                Err(Withheld::Scope)
            );
        }
        assert_eq!(
            project(
                BASE,
                &admission(&["../yes.txt"]),
                &observe(&[untracked("../yes.txt")]),
                None,
                100
            ),
            Err(Withheld::Scope)
        );
    }

    #[test]
    fn incomplete_or_contradictory_evidence_is_not_an_empty_plan() {
        let a = admission(&["yes.txt"]);
        let r = untracked("yes.txt");
        let rows = [r];
        let o = observe(&rows);
        for bad in [
            Observation {
                verified_baseline: false,
                ..o
            },
            Observation {
                verified_status: false,
                ..o
            },
            Observation {
                verified_claims: false,
                ..o
            },
            Observation { facts: &[], ..o },
        ] {
            assert_eq!(project(BASE, &a, &bad, None, 100), Err(Withheld::Evidence));
        }
        assert_eq!(
            project(
                BASE,
                &a,
                &observe(&[Fact {
                    baseline: Baseline::Unknown,
                    ..r
                }]),
                None,
                100
            ),
            Err(Withheld::Evidence)
        );
        assert_eq!(
            project(
                BASE,
                &a,
                &observe(&[Fact {
                    current: Current::Unverified,
                    ..r
                }]),
                None,
                100
            ),
            Err(Withheld::Evidence)
        );
        assert_eq!(
            project(
                BASE,
                &a,
                &observe(&[
                    r,
                    Fact {
                        status: Status::Other,
                        ..r
                    }
                ]),
                None,
                100
            ),
            Err(Withheld::Evidence)
        );
        assert!(
            project(
                BASE,
                &a,
                &observe(&[Fact {
                    claim: Claim::Conflicting,
                    ..r
                }]),
                None,
                100
            )
            .unwrap()
            .candidates
            .is_empty()
        );
    }

    #[test]
    fn default_clamped_candidate_limits_and_evidence_budget() {
        let labels: Vec<_> = (0..=MAX_FACTS).map(|n| format!("file-{n}.txt")).collect();
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        let rows: Vec<_> = labels.iter().map(|p| untracked(p)).collect();
        let a = admission(&labels[..101]);
        let o = observe(&rows[..101]);
        for (input, expected) in [
            (None, 50),
            (Some(0), 1),
            (Some(1), 1),
            (Some(100), 100),
            (Some(usize::MAX), 100),
        ] {
            let p = project(BASE, &a, &o, input, 100).unwrap();
            assert_eq!(p.candidates.len(), expected);
            assert_eq!(p.candidates[expected - 1].path, labels[expected - 1]);
        }
        assert_eq!(
            project(BASE, &admission(&labels), &observe(&rows), None, 100),
            Err(Withheld::Bounds)
        );
    }

    #[test]
    fn no_scope_keys_in_debug_and_unknown_proofs_refuse_whole_set() {
        let scope = Scope {
            workspace: "workspace-not-for-logs",
            task: "task-not-for-logs",
            ..BASE
        };
        let only = untracked("yes.txt");
        let rows = [only];
        let a = Admission {
            scope,
            ..admission(&["yes.txt"])
        };
        let o = Observation {
            scope,
            ..observe(&rows)
        };
        let p = project(scope, &a, &o, None, 100).unwrap();
        assert_eq!(format!("{scope:?}"), "Scope { .. }");
        assert!(!format!("{p:?}").contains("not-for-logs"));
        for bad in [
            Fact {
                status: Status::Unknown,
                ..only
            },
            Fact {
                claim: Claim::Unknown,
                ..only
            },
        ] {
            let rows = [untracked("other.txt"), bad];
            assert_eq!(
                project(
                    BASE,
                    &admission(&["other.txt", "yes.txt"]),
                    &observe(&rows),
                    Some(1),
                    100
                ),
                Err(Withheld::Evidence)
            );
        }
    }

    #[test]
    fn ttl_never_extends_snapshot_or_owner_window() {
        let a = admission(&[]);
        let o = observe(&[]);
        assert_eq!(
            project(BASE, &a, &o, None, 100).unwrap().expires_ms,
            900_100
        );
        assert_eq!(
            project(
                BASE,
                &Admission {
                    valid_until_ms: 180,
                    ..a
                },
                &Observation {
                    valid_until_ms: 160,
                    ..o
                },
                None,
                100
            )
            .unwrap()
            .expires_ms,
            160
        );
        assert_eq!(
            project(
                BASE,
                &Admission {
                    valid_until_ms: 100,
                    ..a
                },
                &o,
                None,
                100
            ),
            Err(Withheld::Expired)
        );
        assert_eq!(
            project(
                BASE,
                &a,
                &Observation {
                    observed_ms: 101,
                    ..o
                },
                None,
                100
            ),
            Err(Withheld::Expired)
        );
        assert_eq!(
            project(BASE, &a, &o, None, u64::MAX),
            Err(Withheld::Expired)
        );
    }
}
