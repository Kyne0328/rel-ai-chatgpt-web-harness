//! Released Home → Projects card. Static, bounded presentation only: neither
//! normal project paths nor any active connection/session enter this recipe.

use std::fmt::Write;

pub const SCHEMA: u8 = 1;
pub const MAX_BYTES: usize = 2_048;
pub const ROW_LIMIT: usize = 6;

fn status(has_error: bool, blocked: bool, exists: bool) -> &'static str {
    if has_error || blocked {
        "needs attention"
    } else if !exists {
        "unavailable"
    } else {
        "ready"
    }
}

/// The key is (known error << 2) | (known blocked << 1) | known folder exists.
/// The browser falls back to the unchanged release component when it cannot
/// take those facts from the existing Dashboard slices or there is activity.
/// Here "ready" is only the released available-folder summary.
pub fn recipe() -> String {
    let mut out = format!(
        r#"{{"schemaVersion":{SCHEMA},"rowLimit":{ROW_LIMIT},"card":{{"className":"card","heading":"Projects","headClass":"card-head","manage":"Manage","manageClass":"section-action","bodyClass":"card-body compact-workspace-list","rowClass":"compact-workspace","pathClass":"compact-workspace-path","emptyClass":"empty","empty":"No projects added yet. ","emptyAction":"Add your first project","emptyActionClass":"buttonlike secondary compact-button"}},"status":["#
    );
    for index in 0..8 {
        if index != 0 {
            out.push(',');
        }
        let text = status(index & 4 != 0, index & 2 != 0, index & 1 != 0);
        write!(out, r#""{text}""#).unwrap();
    }
    out.push_str("]}");
    assert!(out.len() <= MAX_BYTES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_status_and_empty_navigation_match_the_bounded_release_subset() {
        assert_eq!(
            (0..8)
                .map(|index| status(index & 4 != 0, index & 2 != 0, index & 1 != 0))
                .collect::<Vec<_>>(),
            [
                "unavailable",
                "ready",
                "needs attention",
                "needs attention",
                "needs attention",
                "needs attention",
                "needs attention",
                "needs attention",
            ],
        );
        let body = recipe();
        assert!(body.len() < 1_024);
        assert!(body.contains(r#""rowLimit":6"#));
        assert!(body.contains(r#""emptyAction":"Add your first project""#));
        assert!(!body.contains("href"));
        assert!(!body.contains("active"));
    }
}
