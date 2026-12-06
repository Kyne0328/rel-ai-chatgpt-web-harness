//! Read-only, in-memory fold of complete owner-supplied process generations.
//!
//! A fence is independently admitted by the caller. This code cannot establish
//! authoritative latest generation/revision, ownership, or source completeness;
//! it only checks that a redacted event stream agrees with those supplied facts.
//! It is not a process manager, persistence format, permission check, or MCP tool.
use crate::process_list_projection::{Phase, Record, Row, Scope, Snapshot};
use std::{collections::BTreeMap, num::NonZeroU64};

const MAX_RECORDS: usize = 4096;
const MAX_EVENTS: usize = 16_384;

#[derive(Clone, Copy)]
pub(crate) struct Fence {
    pub(crate) scope: Scope,
    // This must be an owner-attested, monotonically ordered generation number.
    pub(crate) generation: NonZeroU64,
    pub(crate) revision: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Completeness {
    // Every event since creation of this generation is present.
    FromGenesis,
    // Neither a valid prefix nor a truncated history is a roster.
    PrefixOnly,
}

pub(crate) struct Batch<'a> {
    pub(crate) fence: Fence,
    pub(crate) completeness: Completeness,
    pub(crate) observed_ms: u64,
    pub(crate) expires_ms: u64,
    pub(crate) events: &'a [Event<'a>],
}

#[derive(Clone, Copy)]
pub(crate) struct Event<'a> {
    pub(crate) fence: Fence,
    pub(crate) id: &'a str,
    pub(crate) at_ms: u64,
    pub(crate) change: Change,
}

#[derive(Clone, Copy)]
pub(crate) enum Change {
    Register,
    Advance(Phase),
}

pub(crate) enum Fold<'a> {
    Unavailable,
    Stale,
    Observed(Roster<'a>),
}

pub(crate) struct Roster<'a> {
    fence: Fence,
    observed_ms: u64,
    expires_ms: u64,
    records: Vec<Record<'a>>,
}

impl Roster<'_> {
    pub(crate) fn snapshot(&self) -> Snapshot<'_> {
        Snapshot::Observed {
            scope: self.fence.scope,
            observed_ms: self.observed_ms,
            expires_ms: self.expires_ms,
            records: &self.records,
        }
    }
}

fn id_admitted(id: &str) -> bool {
    id.strip_prefix("proc_").is_some_and(|opaque| {
        (20..=160).contains(&opaque.len())
            && opaque
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

fn terminal(phase: Phase) -> bool {
    matches!(phase, Phase::Stopped | Phase::Exited | Phase::Failed)
}

// This is a conservative history contract, not the stock controller's full
// set of OS recovery paths. Resolving an orphan to a terminal outcome needs
// a future authoritative publisher; the fold never guesses it nor reopens it.
fn allowed(from: Phase, to: Phase) -> bool {
    use Phase::*;
    from != to
        && !terminal(from)
        && (terminal(to)
            || matches!(
                (from, to),
                (Starting, Running | Stopping | Orphaned)
                    | (Running, Stopping | Orphaned)
                    | (Stopping, Orphaned)
            ))
}

pub(crate) fn fold<'a>(admitted: Fence, now_ms: u64, batch: Batch<'a>) -> Fold<'a> {
    let Batch {
        fence,
        completeness,
        observed_ms,
        expires_ms,
        events,
    } = batch;
    if fence.scope != admitted.scope
        || completeness != Completeness::FromGenesis
        || expires_ms <= observed_ms
        || now_ms < observed_ms
        || events.len() > MAX_EVENTS
        || fence.revision != events.len() as u64
    {
        return Fold::Unavailable;
    }

    let mut by_id = BTreeMap::<&str, (usize, u64)>::new();
    let mut records = Vec::<Record<'a>>::new();
    for (offset, event) in events.iter().enumerate() {
        if event.fence.scope != admitted.scope
            || event.fence.generation != fence.generation
            || event.fence.revision != offset as u64 + 1
            || event.at_ms > observed_ms
            || !id_admitted(event.id)
        {
            return Fold::Unavailable;
        }
        match event.change {
            Change::Register => {
                if by_id.contains_key(event.id) || records.len() == MAX_RECORDS {
                    return Fold::Unavailable;
                }
                by_id.insert(event.id, (records.len(), event.at_ms));
                records.push(Record {
                    scope: admitted.scope,
                    row: Row {
                        id: event.id,
                        phase: Phase::Starting,
                        started_ms: event.at_ms,
                        ended_ms: None,
                    },
                });
            }
            Change::Advance(phase) => {
                let Some((index, last_ms)) = by_id.get_mut(event.id) else {
                    return Fold::Unavailable;
                };
                let row = &mut records[*index].row;
                if event.at_ms < *last_ms || !allowed(row.phase, phase) {
                    return Fold::Unavailable;
                }
                row.phase = phase;
                row.ended_ms = terminal(phase).then_some(event.at_ms);
                *last_ms = event.at_ms;
            }
        }
    }

    // Do not disclose freshness for malformed or wrong-scope material, even
    // if the supplied metadata claimed an older cursor or expiry.
    let incoming = (fence.generation, fence.revision);
    let expected = (admitted.generation, admitted.revision);
    if incoming > expected {
        return Fold::Unavailable;
    }
    if incoming < expected || now_ms >= expires_ms {
        return Fold::Stale;
    }

    Fold::Observed(Roster {
        fence,
        observed_ms,
        expires_ms,
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_list_projection::{Projection, Selection, project};

    const A: &str = "proc_aaaaaaaaaaaaaaaaaaaa";
    const B: &str = "proc_bbbbbbbbbbbbbbbbbbbb";
    const SCOPE: Scope = Scope {
        owner_key: [1; 32],
        workspace_key: [2; 32],
    };

    fn fence(revision: u64) -> Fence {
        Fence {
            scope: SCOPE,
            generation: NonZeroU64::new(3).unwrap(),
            revision,
        }
    }

    fn event(revision: u64, id: &str, at_ms: u64, change: Change) -> Event<'_> {
        Event {
            fence: fence(revision),
            id,
            at_ms,
            change,
        }
    }

    fn batch<'a>(events: &'a [Event<'a>]) -> Batch<'a> {
        Batch {
            fence: fence(events.len() as u64),
            completeness: Completeness::FromGenesis,
            observed_ms: 90,
            expires_ms: 100,
            events,
        }
    }

    fn returned<'a>(roster: &'a Roster<'a>, selection: Selection) -> Vec<Row<'a>> {
        let Projection::Observed { rows, .. } = project(SCOPE, roster.snapshot(), 90, selection)
        else {
            panic!("valid corrected roster was not accepted by the projection")
        };
        rows
    }

    #[test]
    fn history_yields_real_p56_projection_and_preserves_start_order_on_ties() {
        let events = [
            event(1, B, 18, Change::Register),
            event(2, A, 18, Change::Register),
            event(3, B, 31, Change::Advance(Phase::Running)),
            event(4, A, 36, Change::Advance(Phase::Running)),
            event(5, B, 41, Change::Advance(Phase::Exited)),
            event(6, A, 45, Change::Advance(Phase::Stopping)),
            event(7, A, 56, Change::Advance(Phase::Orphaned)),
        ];
        let Fold::Observed(roster) = fold(fence(7), 90, batch(&events)) else {
            panic!("complete history was not accepted");
        };
        let active = returned(&roster, Selection::default());
        assert_eq!(
            active,
            [Row {
                id: A,
                phase: Phase::Orphaned,
                started_ms: 18,
                ended_ms: None
            }]
        );
        let mixed = returned(
            &roster,
            Selection {
                include_terminal: true,
                ..Selection::default()
            },
        );
        assert_eq!(
            mixed,
            [
                Row {
                    id: B,
                    phase: Phase::Exited,
                    started_ms: 18,
                    ended_ms: Some(41)
                },
                active[0],
            ]
        );
        assert!(matches!(
            project(SCOPE, roster.snapshot(), 100, Selection::default()),
            Projection::Stale
        ));
    }

    #[test]
    fn verified_zero_is_not_a_prefix_gap_or_unknown_generation() {
        let Fold::Observed(empty) = fold(fence(0), 90, batch(&[])) else {
            panic!("complete zero checkpoint was not accepted");
        };
        assert!(returned(&empty, Selection::default()).is_empty());
        let mut prefix = batch(&[]);
        prefix.completeness = Completeness::PrefixOnly;
        assert!(matches!(fold(fence(0), 90, prefix), Fold::Unavailable));
        let mut gap = batch(&[]);
        gap.fence.revision = 1;
        assert!(matches!(fold(fence(1), 90, gap), Fold::Unavailable));
        assert!(matches!(fold(fence(1), 90, batch(&[])), Fold::Stale));
    }

    #[test]
    fn future_revisions_and_incoherent_times_cannot_be_observed() {
        let one = [event(1, A, 1, Change::Register)];
        assert!(matches!(fold(fence(0), 90, batch(&one)), Fold::Unavailable));
        assert!(matches!(fold(fence(1), 89, batch(&one)), Fold::Unavailable));
        assert!(matches!(fold(fence(1), 100, batch(&one)), Fold::Stale));
        for generation in [2, 4] {
            let mut advertised = batch(&[]);
            advertised.fence.generation = NonZeroU64::new(generation).unwrap();
            let result = fold(fence(0), 90, advertised);
            assert!(matches!(
                (generation, result),
                (2, Fold::Stale) | (4, Fold::Unavailable)
            ));
        }
        let future = [event(1, A, 91, Change::Register)];
        assert!(matches!(
            fold(fence(1), 90, batch(&future)),
            Fold::Unavailable
        ));
    }

    #[test]
    fn scope_or_event_generation_mismatch_cannot_disclose_freshness() {
        let start = event(1, A, 1, Change::Register);
        for scope in [
            Scope {
                owner_key: [7; 32],
                ..SCOPE
            },
            Scope {
                workspace_key: [8; 32],
                ..SCOPE
            },
        ] {
            let mut mixed = start;
            mixed.fence.scope = scope;
            assert!(matches!(
                fold(fence(1), 100, batch(&[mixed])),
                Fold::Unavailable
            ));
            let mut foreign = batch(&[]);
            foreign.fence.scope = scope;
            assert!(matches!(fold(fence(0), 100, foreign), Fold::Unavailable));
        }
        let mut other_epoch = start;
        other_epoch.fence.generation = NonZeroU64::new(2).unwrap();
        assert!(matches!(
            fold(fence(1), 90, batch(&[other_epoch])),
            Fold::Unavailable
        ));
        let gap = event(2, A, 1, Change::Register);
        assert!(matches!(
            fold(fence(1), 90, batch(&[gap])),
            Fold::Unavailable
        ));
    }

    #[test]
    fn no_terminal_reopen_duplicate_register_unknown_advance_or_time_reversal() {
        let start = event(1, A, 15, Change::Register);
        let done = event(2, A, 20, Change::Advance(Phase::Stopped));
        for change in [
            Change::Register,
            Change::Advance(Phase::Running),
            Change::Advance(Phase::Failed),
        ] {
            let events = [start, done, event(3, A, 21, change)];
            assert!(matches!(
                fold(fence(3), 90, batch(&events)),
                Fold::Unavailable
            ));
        }
        for invalid in [
            [start, event(2, A, 14, Change::Advance(Phase::Running))],
            [start, event(2, A, 16, Change::Register)],
            [start, event(1, A, 16, Change::Advance(Phase::Running))],
            [start, event(2, B, 16, Change::Advance(Phase::Running))],
        ] {
            assert!(matches!(
                fold(fence(2), 90, batch(&invalid)),
                Fold::Unavailable
            ));
        }
    }

    #[test]
    fn invalid_ids_and_capacity_excess_fail_without_partial_rows() {
        let giant = vec![event(1, A, 1, Change::Register); MAX_EVENTS + 1];
        assert!(matches!(
            fold(fence(giant.len() as u64), 90, batch(&giant)),
            Fold::Unavailable
        ));
        let ids = (0..=MAX_RECORDS)
            .map(|i| format!("proc_{i:020}"))
            .collect::<Vec<_>>();
        let many = ids
            .iter()
            .enumerate()
            .map(|(i, id)| event(i as u64 + 1, id, 1, Change::Register))
            .collect::<Vec<_>>();
        assert!(matches!(
            fold(fence(many.len() as u64), 90, batch(&many)),
            Fold::Unavailable
        ));
        let invalid = [event(1, "proc_/path", 1, Change::Register)];
        assert!(matches!(
            fold(fence(1), 90, batch(&invalid)),
            Fold::Unavailable
        ));
    }
}
