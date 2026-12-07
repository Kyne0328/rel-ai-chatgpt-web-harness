//! App-service dependency contract. All records are synthetic in-memory values;
//! this does not exercise a runtime manager, open descriptors, or publish rows.
use relai_process_records::{
    Batch, Change, Completeness, Event, Fence, Fold, Phase, Projection, Record, Row, Scope,
    Selection, Snapshot, fold_process_roster, project_process_list,
};
use std::num::NonZeroU64;

const SCOPE: Scope = Scope {
    owner_key: [19; 32],
    workspace_key: [21; 32],
};
const NOW: u64 = 9000;
const EXPIRES: u64 = 9100;

fn fence(revision: u64) -> Fence {
    Fence {
        scope: SCOPE,
        generation: NonZeroU64::new(5).unwrap(),
        revision,
    }
}

#[test]
fn app_service_process_projection_checks_invisible_rows_before_limit_and_filter() {
    // A terminal-only query can legitimately report no rows or a bounded
    // sample. Neither result is permitted for contradictory source data.
    let ids: Vec<_> = (0..=501).map(|i| format!("proc_{i:024}")).collect();
    let mut events: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| Event {
            fence: fence(i as u64 + 1),
            id,
            at_ms: i as u64 + 1,
            change: Change::Register,
        })
        .collect();
    let late = events.len() as u64 + 1;
    events.push(Event {
        fence: fence(late),
        id: &ids[0],
        at_ms: 600,
        change: Change::Advance(Phase::Running),
    });
    events.push(Event {
        fence: fence(late + 1),
        id: &ids[1],
        at_ms: 601,
        change: Change::Advance(Phase::Exited),
    });
    let admitted = fence(events.len() as u64);
    let Fold::Observed(roster) = fold_process_roster(
        admitted,
        NOW,
        Batch {
            fence: admitted,
            completeness: Completeness::FromGenesis,
            observed_ms: NOW,
            expires_ms: EXPIRES,
            events: &events,
        },
    ) else {
        panic!("complete synthetic history did not produce a roster");
    };
    let Snapshot::Observed {
        scope,
        observed_ms,
        expires_ms,
        records,
    } = roster.snapshot()
    else {
        panic!("fold did not emit an observed snapshot");
    };
    assert_eq!(records.len(), 502);
    assert_eq!(records[0].row.phase, Phase::Running);
    assert_eq!(records[0].row.ended_ms, None);
    let active_page = Selection {
        limit: Some(usize::MAX),
        ..Selection::default()
    };
    let terminal_only = Selection {
        terminal_only: true,
        ..Selection::default()
    };
    let Projection::Observed { rows, .. } =
        project_process_list(SCOPE, roster.snapshot(), NOW, active_page)
    else {
        panic!("healthy roster did not emit an active page");
    };
    assert_eq!(rows.len(), 500);
    assert_eq!(rows[0].id, ids[501]);
    assert!(rows.iter().all(|row| row.id != ids[0] && row.id != ids[1]));
    assert_eq!(
        project_process_list(SCOPE, roster.snapshot(), NOW, terminal_only),
        Projection::Observed {
            observed_ms: NOW,
            rows: vec![records[1].row]
        }
    );

    // Only the fake external snapshot carries the contradiction. A recent
    // stamp does not replace lifecycle evidence. Validate before selection
    // and before disclosure that this roster expired.
    let mut untrusted = records.to_vec();
    untrusted[0] = Record {
        scope,
        row: Row {
            ended_ms: Some(602),
            ..records[0].row
        },
    };
    let snapshot = Snapshot::Observed {
        scope,
        observed_ms,
        expires_ms,
        records: &untrusted,
    };
    for query in [active_page, terminal_only] {
        for now in [NOW, EXPIRES] {
            assert_eq!(
                project_process_list(SCOPE, snapshot, now, query),
                Projection::Unavailable
            );
        }
    }
    assert_eq!(
        project_process_list(SCOPE, roster.snapshot(), EXPIRES, terminal_only),
        Projection::Stale
    );
}
