//! Optional Windows menubar correction only. Inputs are measured physical
//! pixels; the base desktop's placement/minimum-size policy is not recalculated.
pub(super) fn fit(
    before: u32,
    after: u32,
    outer: u32,
    y: i32,
    top: i32,
    span: u32,
) -> Option<(i32, i32)> {
    if after == 0 || after >= before || outer < after || outer >= span {
        return None;
    }
    let height = outer.saturating_add(before - after).min(span);
    let high = i64::from(top) + i64::from(span) - i64::from(height);
    let y = i64::from(y).clamp(i64::from(top), high);
    Some((height.try_into().ok()?, y.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::fit;
    #[test]
    fn uses_only_measured_loss_and_existing_anchor() {
        assert_eq!(fit(623, 603, 657, 90, 0, 800), Some((677, 90)));
        assert_eq!(fit(800, 764, 822, -1150, -1440, 1440), Some((858, -1150)));
        assert_eq!(fit(720, 681, 733, 70, 0, 800), Some((772, 28)));
    }
    #[test]
    fn respects_monitor_insets_and_narrow_work_areas() {
        assert_eq!(fit(680, 620, 665, -820, -780, 700), Some((700, -780)));
        assert_eq!(fit(800, 720, 755, 210, 100, 800), Some((800, 100)));
        assert_eq!(fit(900, 865, 920, 100, 0, 900), None);
    }
    #[test]
    fn never_adjusts_equal_growing_or_missing_content() {
        assert_eq!(fit(620, 620, 680, 20, 0, 800), None);
        assert_eq!(fit(600, 620, 680, 20, 0, 800), None);
        assert_eq!(fit(620, 0, 680, 20, 0, 800), None);
        assert_eq!(fit(620, 590, 580, 20, 0, 800), None);
    }
}
