//! Read-only structured edit batch budgeting from trusted observations.
//! The host owns the configured limits, paths, stat and serialization. No
//! edit content, descriptor, workspace authorization, or mutation enters
//! here. Forecast acceptance never bypasses the real snapshot/commit recheck.

#[repr(i32)]
#[derive(Debug, PartialEq, Eq)]
pub enum BatchShape {
    Empty = -1,
    TooMany = -2,
    Detailed = 0,
    Compact = 1,
}

pub fn shape(rows: u32, maximum: u32, compact_after: u32) -> BatchShape {
    if rows == 0 {
        BatchShape::Empty
    } else if rows > maximum {
        BatchShape::TooMany
    } else if rows > compact_after {
        BatchShape::Compact
    } else {
        BatchShape::Detailed
    }
}

#[derive(Debug, PartialEq)]
pub enum Budget {
    Available(f64),
    Exceeded(f64),
}

pub fn extend(used: f64, observed: f64, maximum: f64) -> Option<Budget> {
    // All valid host observations are nonnegative integers. Keep IEEE-754
    // addition to preserve even the reported count of an excessive sparse
    // file whose Node stat size is not a safe integer.
    if ![used, observed, maximum]
        .into_iter()
        .all(|n| n.is_finite() && n >= 0.0 && n.fract() == 0.0)
        || used > maximum
    {
        return None;
    }
    let total = used + observed;
    if !total.is_finite() {
        return None;
    }
    Some(if total > maximum {
        Budget::Exceeded(total)
    } else {
        Budget::Available(total)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_edit_count_and_receipt_compaction_are_inclusive() {
        use BatchShape::*;
        for (rows, expected) in [
            (0, Empty),
            (20, Detailed),
            (21, Compact),
            (100, Compact),
            (101, TooMany),
        ] {
            assert_eq!(shape(rows, 100, 20), expected);
        }
    }

    #[test]
    fn planned_bytes_and_replacements_report_the_exact_first_excess() {
        use Budget::*;
        for maximum in [500.0, 8_388_608.0, 67_108_864.0] {
            assert_eq!(
                extend(maximum - 1.0, 1.0, maximum),
                Some(Available(maximum))
            );
            assert_eq!(
                extend(maximum - 1.0, 2.0, maximum),
                Some(Exceeded(maximum + 1.0))
            );
            let huge = 9_007_199_254_740_992.0;
            assert_eq!(extend(1.0, huge, maximum), Some(Exceeded(1.0 + huge)));
        }
        assert_eq!(extend(f64::NAN, 1.0, 500.0), None);
        assert_eq!(extend(0.0, -1.0, 500.0), None);
        assert_eq!(extend(0.0, 0.5, 500.0), None);
        assert_eq!(extend(501.0, 0.0, 500.0), None);
    }
}
