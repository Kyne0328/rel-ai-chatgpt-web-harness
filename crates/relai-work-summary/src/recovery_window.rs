//! Recovery evidence order from an admitted Work snapshot. The cursor holds
//! only a source and count; display values/record identity never enter it.
pub const PRESENT: u32 = 1;
pub const CONTROL: u32 = 2;
pub const RUNNING: u32 = 4;
pub const EXHAUSTED: u32 = 8;
pub const INITIAL: u32 = 0;
pub const WORKFLOW: u32 = 1;
pub const DONE: u32 = 2;
pub const KEEP: u32 = 16;
const LANE_MASK: u32 = 3;
const HORIZON: u32 = 3;

pub(crate) fn eligible_activity(facts: u32) -> bool {
    facts & (PRESENT | CONTROL | RUNNING) == PRESENT
}

/// Low two cursor bits name the next source: 0=activity, 1=workflow, 2=done.
/// Remaining cursor bits count eligible activities or checked workflow rows.
/// The receipt adds KEEP if the current row belongs in the summary.
pub fn advance(cursor: u32, facts: u32) -> Option<u32> {
    let lane = cursor & LANE_MASK;
    let used = cursor >> 2;
    if used >= HORIZON || facts > EXHAUSTED || lane >= DONE {
        return None;
    }
    if facts == EXHAUSTED {
        return Some(if lane == 0 && used == 0 {
            WORKFLOW
        } else {
            DONE
        });
    }

    let (keep, consumed) = if lane == 0 {
        let keep = eligible_activity(facts);
        (keep, u32::from(keep))
    } else if facts & !PRESENT == 0 {
        (facts & PRESENT != 0, 1)
    } else {
        return None;
    };
    let used = used + consumed;
    let next = if used == HORIZON {
        DONE
    } else {
        (used << 2) | lane
    };
    Some(next | if keep { KEEP } else { 0 })
}

/// Each source iterator is newest first. Do not observe older rows after
/// the window is complete, or inspect workflow evidence when activity wins.
pub(crate) fn collect<T>(
    activity: impl Iterator<Item = Option<T>>,
    workflow: impl Iterator<Item = Option<T>>,
) -> Vec<T> {
    let mut cursor = INITIAL;
    let mut result = Vec::new();
    for (source, rows) in [
        (
            INITIAL,
            &mut activity.into_iter() as &mut dyn Iterator<Item = Option<T>>,
        ),
        (
            WORKFLOW,
            &mut workflow.into_iter() as &mut dyn Iterator<Item = Option<T>>,
        ),
    ] {
        if cursor & LANE_MASK != source {
            break;
        }
        loop {
            let row = rows.next();
            let facts = match &row {
                Some(Some(_)) => PRESENT,
                Some(None) => 0,
                None => EXHAUSTED,
            };
            let step = advance(cursor, facts).expect("internal cursor");
            if step & KEEP != 0 {
                result.extend(row.flatten());
            }
            cursor = step & !KEEP;
            if cursor & LANE_MASK != source {
                break;
            }
        }
    }
    result.reverse();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activities_filter_before_horizon_workflow_consumes_empty_positions() {
        assert_eq!(
            collect(
                [Some(5), None, Some(3), None, Some(1), Some(0)].into_iter(),
                [Some(9)].into_iter()
            ),
            [1, 3, 5]
        );
        assert_eq!(
            collect(
                [None, None].into_iter(),
                [None, Some(2), None, Some(0)].into_iter()
            ),
            [2]
        );
        assert_eq!(advance(INITIAL, PRESENT | CONTROL), Some(INITIAL));
        assert_eq!(advance(INITIAL, PRESENT | RUNNING), Some(INITIAL));
        assert_eq!(advance(INITIAL, EXHAUSTED), Some(WORKFLOW));
        assert_eq!(advance(WORKFLOW, PRESENT | RUNNING), None);
        assert_eq!(advance(DONE, 0), None);
    }
}
