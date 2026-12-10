//! Pure projection of a pre-authorized managed-process snapshot.
//!
//! Neither equality nor a constructed `Scope` establishes authority. The caller
//! must already have the independently admitted scope and obtain its snapshot
//! from the lifecycle owner. This module does not wire a producer or MCP tool.
use crate::evidence::{MAX_SNAPSHOT_ROWS, Phase, Record, Row, Scope, valid_record_id};
use alloc::{collections::BTreeSet, vec::Vec};
use core::cmp::Reverse;

const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIST_LIMIT: usize = 500;
#[derive(Clone, Copy)]
pub enum Snapshot<'a> {
    Unavailable,
    Observed {
        scope: Scope,
        observed_ms: u64,
        expires_ms: u64,
        records: &'a [Record<'a>],
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    pub phase: Option<Phase>,
    pub include_terminal: bool,
    // Internal selector only; not a claim that terminalOnly is a public argument.
    pub terminal_only: bool,
    pub limit: Option<usize>,
}

impl Selection {
    pub fn admits(self, phase: Phase) -> bool {
        let include_terminal =
            self.include_terminal || self.terminal_only || self.phase.is_some_and(Phase::terminal);
        self.phase.is_none_or(|wanted| phase == wanted)
            && (!self.terminal_only || phase.terminal())
            && (include_terminal || !phase.terminal())
    }

    pub fn order_stamp<T>(self, started: T, ended: Option<T>) -> T {
        if self.terminal_only {
            ended.unwrap_or(started)
        } else {
            started
        }
    }

    pub fn page_limit(self) -> usize {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIST_LIMIT)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Projection<'a> {
    Unavailable,
    Stale,
    Observed {
        observed_ms: u64,
        rows: Vec<Row<'a>>,
    },
}

// 'activeOnly: false' on the stock path does not independently admit
// terminal rows. In the seven allowed phases, every non-terminal row is
// active or orphaned, so an active-only option would be a no-op here.
pub fn project<'a>(
    admitted: Scope,
    snapshot: Snapshot<'a>,
    now_ms: u64,
    selection: Selection,
) -> Projection<'a> {
    let Snapshot::Observed {
        scope,
        observed_ms,
        expires_ms,
        records,
    } = snapshot
    else {
        return Projection::Unavailable;
    };
    if scope != admitted || expires_ms <= observed_ms || now_ms < observed_ms {
        return Projection::Unavailable;
    }
    // A mismatched/invalid roster is not known empty and must not leak an
    // otherwise valid subset. Check before disclosing freshness or counts.
    if records.len() > MAX_SNAPSHOT_ROWS {
        return Projection::Unavailable;
    }
    let mut ids = BTreeSet::new();
    if !records.iter().all(|record| {
        let row = record.row;
        record.scope == admitted
            && row.started_ms <= observed_ms
            && row.ended_ms.is_none_or(|end| {
                row.phase.terminal() && (row.started_ms..=observed_ms).contains(&end)
            })
            && valid_record_id(row.id)
            && ids.insert(row.id)
    }) {
        return Projection::Unavailable;
    }
    if now_ms >= expires_ms {
        return Projection::Stale;
    }
    let mut rows = records
        .iter()
        .map(|entry| entry.row)
        .filter(|row| selection.admits(row.phase))
        .collect::<Vec<_>>();
    // Stable ties preserve owner-supplied record order.
    rows.sort_by_key(|row| Reverse(selection.order_stamp(row.started_ms, row.ended_ms)));
    rows.truncate(selection.page_limit());
    Projection::Observed { observed_ms, rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};
    use std::println;
    const SCOPE: Scope = Scope {
        owner_key: [1; 32],
        workspace_key: [2; 32],
    };
    fn row(id: &str, phase: Phase, started_ms: u64, ended_ms: Option<u64>) -> Record<'_> {
        Record {
            scope: SCOPE,
            row: Row {
                id,
                phase,
                started_ms,
                ended_ms,
            },
        }
    }
    fn fixture<'a>(records: &'a [Record<'a>]) -> Snapshot<'a> {
        Snapshot::Observed {
            scope: SCOPE,
            observed_ms: 90,
            expires_ms: 100,
            records,
        }
    }
    fn rows<'a>(records: &'a [Record<'a>], selection: Selection) -> Vec<&'a str> {
        let Projection::Observed { rows, .. } = project(SCOPE, fixture(records), 90, selection)
        else {
            panic!("validated fixture was not observed")
        };
        rows.into_iter().map(|row| row.id).collect()
    }
    #[test]
    fn unavailable_stale_and_empty_are_distinct() {
        assert_eq!(
            project(SCOPE, Snapshot::Unavailable, 90, Selection::default()),
            Projection::Unavailable
        );
        assert_eq!(
            project(SCOPE, fixture(&[]), 89, Selection::default()),
            Projection::Unavailable
        );
        assert_eq!(
            project(SCOPE, fixture(&[]), 90, Selection::default()),
            Projection::Observed {
                observed_ms: 90,
                rows: vec![]
            }
        );
        assert_eq!(
            project(SCOPE, fixture(&[]), 100, Selection::default()),
            Projection::Stale
        );
    }
    #[test]
    fn scope_mismatch_never_discloses_even_freshness() {
        let mut process = row("proc_11111111111111111111", Phase::Running, 1, None);
        for unrelated in [
            Scope {
                owner_key: [33; 32],
                ..SCOPE
            },
            Scope {
                workspace_key: [44; 32],
                ..SCOPE
            },
        ] {
            assert_eq!(
                project(unrelated, fixture(&[process]), 100, Selection::default()),
                Projection::Unavailable
            );
            process.scope = unrelated;
            assert_eq!(
                project(SCOPE, fixture(&[process]), 100, Selection::default()),
                Projection::Unavailable
            );
        }
    }
    #[test]
    fn phase_order_fallback_and_stable_ties() {
        let [a, b, c, d, e, f, g] = [
            "proc_11111111111111111111",
            "proc_22222222222222222222",
            "proc_33333333333333333333",
            "proc_44444444444444444444",
            "proc_55555555555555555555",
            "proc_66666666666666666666",
            "proc_77777777777777777777",
        ];
        let records = [
            row(a, Phase::Starting, 60, None),
            // Equal startedAt timestamps deliberately arrive in descending ID
            // order. Stock stable sorting must never add an ID tie-breaker.
            row(c, Phase::Stopping, 80, None),
            row(b, Phase::Running, 80, None),
            row(d, Phase::Orphaned, 70, None),
            row(e, Phase::Stopped, 1, Some(90)),
            row(f, Phase::Exited, 50, Some(60)),
            row(g, Phase::Failed, 61, None),
        ];
        assert_eq!(rows(&records, Selection::default()), [c, b, d, a]);
        assert_eq!(
            rows(
                &records,
                Selection {
                    limit: Some(1),
                    ..Selection::default()
                }
            ),
            [c],
            "limit applies after stable ordering"
        );
        assert_eq!(
            rows(
                &records,
                Selection {
                    phase: Some(Phase::Running),
                    limit: Some(1),
                    ..Selection::default()
                }
            ),
            [b],
            "active phase filter applies before the limit"
        );
        assert_eq!(
            rows(
                &records,
                Selection {
                    include_terminal: true,
                    ..Selection::default()
                }
            ),
            [c, b, d, g, a, f, e]
        );
        assert_eq!(
            rows(
                &records,
                Selection {
                    terminal_only: true,
                    ..Selection::default()
                }
            ),
            [e, g, f]
        );
        assert_eq!(
            rows(
                &records,
                Selection {
                    phase: Some(Phase::Exited),
                    ..Selection::default()
                }
            ),
            [f]
        );
        assert!(
            rows(
                &records,
                Selection {
                    phase: Some(Phase::Orphaned),
                    terminal_only: true,
                    ..Selection::default()
                }
            )
            .is_empty()
        );
    }
    #[test]
    fn bounds_and_malformed_rosters_fail_closed() {
        let ids = (0..=500)
            .map(|i| format!("proc_{i:020}"))
            .collect::<Vec<_>>();
        let records = ids
            .iter()
            .map(|id| row(id, Phase::Running, 50, None))
            .collect::<Vec<_>>();
        let expected = ids.iter().map(|id| id.as_str()).collect::<Vec<_>>();
        assert_eq!(rows(&records, Selection::default()), expected[..100]);
        assert_eq!(
            rows(
                &records,
                Selection {
                    limit: Some(usize::MAX),
                    ..Selection::default()
                }
            ),
            expected[..500]
        );
        assert_eq!(
            rows(
                &records,
                Selection {
                    limit: Some(0),
                    ..Selection::default()
                }
            ),
            [&ids[0]]
        );
        for invalid in [
            vec![records[0]; MAX_SNAPSHOT_ROWS + 1],
            vec![records[0], records[0]],
            vec![row("proc_/path", Phase::Running, 50, None)],
            vec![row(&ids[0], Phase::Exited, 50, Some(49))],
            vec![row(&ids[0], Phase::Running, 200, None)],
        ] {
            assert_eq!(
                project(SCOPE, fixture(&invalid), 90, Selection::default()),
                Projection::Unavailable
            );
        }
    }

    #[test]
    fn an_end_stamp_cannot_turn_active_or_orphaned_status_into_exit_evidence() {
        let good = row("proc_verified_terminal_001", Phase::Exited, 10, Some(18));
        let missing = row("proc_unknown_end_stamp_002", Phase::Failed, 13, None);
        let select = Selection {
            include_terminal: true,
            ..Selection::default()
        };
        assert!(matches!(
            project(SCOPE, fixture(&[good, missing]), 90, select),
            Projection::Observed { rows, .. } if rows.len() == 2
        ));
        for phase in [
            Phase::Starting,
            Phase::Running,
            Phase::Stopping,
            Phase::Orphaned,
        ] {
            let contradictory = row("proc_conflicting_stamp_003", phase, 15, Some(19));
            for now in [90, 100] {
                assert_eq!(
                    project(SCOPE, fixture(&[good, contradictory]), now, select),
                    Projection::Unavailable
                );
            }
        }
    }

    #[test]
    fn emits_shared_stock_terminal_projection() {
        let a = "proc_ownernew_abcdefghijk";
        let b = "proc_ownerold_abcdefghijk";
        let records = [
            row(b, Phase::Stopped, 15, Some(30)),
            row(a, Phase::Exited, 40, Some(45)),
        ];
        let mark = |id| if id == a { "owner-new" } else { "owner-old" };
        let run = |options| {
            rows(&records, options)
                .into_iter()
                .map(mark)
                .collect::<Vec<_>>()
        };
        let def = run(Selection::default());
        let history = run(Selection {
            include_terminal: true,
            ..Selection::default()
        });
        let latest = run(Selection {
            include_terminal: true,
            limit: Some(1),
            ..Selection::default()
        });
        let stopped = run(Selection {
            phase: Some(Phase::Stopped),
            ..Selection::default()
        });
        assert_eq!(def.len(), 0);
        assert_eq!(history, ["owner-new", "owner-old"]);
        assert_eq!(latest, ["owner-new"]);
        assert_eq!(stopped, ["owner-old"]);
        println!(
            "SHARED_STOCK_PROJECTION:{}:{}:{}",
            def.len(),
            history.len(),
            history.join(",")
        );
    }
}
