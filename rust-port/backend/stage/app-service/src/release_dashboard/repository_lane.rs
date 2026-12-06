//! Pure Diagnostics projection of one existing granted-file admission slot.
//! The normal launcher/transport owns the slot and Dashboard authorization.
//! There is no mutation, timing, polling, or client identity in this view.
use serde_json::{Value, json};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub struct RepositoryLane {
    grant_alias: String,
    occupied: Weak<AtomicBool>,
}

impl RepositoryLane {
    /// Only a present normal read grant supplies its existing occupied bit.
    /// The Diagnostics handle cannot mutate or retain that grant's lifetime.
    pub(crate) fn observe(grant_alias: &str, occupied: &Arc<AtomicBool>) -> Option<Self> {
        if grant_alias.is_empty()
            || grant_alias.len() > 80
            || !grant_alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return None;
        }
        Some(Self {
            grant_alias: grant_alias.to_owned(),
            occupied: Arc::downgrade(occupied),
        })
    }

    /// The caller has already authenticated the normal Dashboard and has
    /// built the normalized Diagnostics response. Absence, a wrong scope,
    /// closed grant, error, or an existing resource provider is unchanged.
    pub fn project(lane: Option<&Self>, (status, mut report): (u16, Value)) -> (u16, Value) {
        let Some(lane) = lane else {
            return (status, report);
        };
        if status != 200
            || report["ok"] != true
            || !matches!(report.get("resourceDiagnostics"), Some(Value::Null))
            || !report["scope"]["workspace"]
                .as_str()
                .is_some_and(|alias| alias.is_empty() || alias == lane.grant_alias)
        {
            return (status, report);
        }
        let Some(occupied) = lane.occupied.upgrade() else {
            return (status, report);
        };
        let active = usize::from(occupied.load(Ordering::Acquire));
        let (limit, queued) = (1, 0);
        report["resourceDiagnostics"] = json!({
            "host":{"lanes":{"repositoryQuery":{"limit":limit,"active":active,"queued":queued}}},
        });
        if let Some(text) = report["reportText"]
            .as_str()
            .and_then(|text| lane_in_report_text(text, active, limit, queued))
        {
            report["reportText"] = json!(text);
        }
        (status, report)
    }
}

/// The stock copy/export text prints the admitted lane. Place its line before
/// the findings so it survives both the ordinary and native text bounds.
/// This is an admission observation only, not a memory or queue-age sample.
fn lane_in_report_text(text: &str, active: usize, limit: usize, queued: usize) -> Option<String> {
    const CAP: usize = 30_000;
    const TRUNCATED: &str = "\n[diagnostic text truncated]";
    const FINDINGS: &str = "\nFindings: ";

    if !text.starts_with("Rel.AI MCP diagnostic report\nGenerated: ") {
        return None;
    }
    let previous = text.strip_suffix(TRUNCATED).unwrap_or(text);
    let (head, findings) = previous.split_once(FINDINGS)?;
    let line = format!(
        "\n\n  repositoryQuery: active {active} / limit {limit}, queued {queued}, oldest wait ms unknown; no queued blocker",
    );
    let mut text_with_lane = format!("{head}{line}{FINDINGS}{findings}");
    let needs_marker = previous.len() != text.len() || text_with_lane.len() > CAP;
    if text_with_lane.len() > CAP {
        text_with_lane.truncate(text_with_lane.floor_char_boundary(CAP));
    }
    if needs_marker {
        text_with_lane.push_str(TRUNCATED);
    }
    Some(text_with_lane)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY: &str = "Rel.AI MCP diagnostic report\nGenerated: 2026-12-05T00:00:00.000Z\nScope: all workspaces\nFindings: 0 blocking, 1 warnings, 0 recommendations";

    fn report(alias: &str) -> (u16, Value) {
        (
            200,
            json!({
                "ok":true, "scope":{"workspace":alias},
                "resourceDiagnostics":null, "reportText":SUMMARY
            }),
        )
    }

    #[test]
    fn report_text_and_wire_share_same_owned_admission_fact() {
        let held = Arc::new(AtomicBool::new(false));
        let lane = RepositoryLane::observe("fixture", &held).unwrap();
        for (alias, active) in [("", 0), ("fixture", 1), ("fixture", 0)] {
            held.store(active == 1, Ordering::Release);
            let (status, result) = RepositoryLane::project(Some(&lane), report(alias));
            assert_eq!(status, 200);
            assert_eq!(
                result["resourceDiagnostics"],
                json!({"host":{"lanes":{"repositoryQuery":{"limit":1,"active":active,"queued":0}}}})
            );
            let line = format!(
                "  repositoryQuery: active {active} / limit 1, queued 0, oldest wait ms unknown; no queued blocker"
            );
            let text = result["reportText"].as_str().unwrap();
            assert_eq!(text.lines().filter(|value| *value == &line).count(), 1);
            assert!(text.find(&line) < text.find("\nFindings: "));
            assert!(!text.contains("Physical"));
        }
        for alias in ["other", "Fixture"] {
            assert_eq!(RepositoryLane::project(Some(&lane), report(alias)), report(alias));
        }
        assert_eq!(RepositoryLane::project(None, report("")), report(""));
        drop(held);
        assert_eq!(RepositoryLane::project(Some(&lane), report("")), report(""));
    }

    #[test]
    fn lane_text_does_not_replace_fallback_and_retains_utf8_bounds() {
        let mut capped = SUMMARY.to_owned();
        while capped.len() < 30_000 {
            capped.push('🧪');
        }
        capped.push_str("\n[diagnostic text truncated]");
        let text = lane_in_report_text(&capped, 1, 1, 0).unwrap();
        assert!(text.len() <= 30_000 + "\n[diagnostic text truncated]".len());
        assert_eq!(text.matches("[diagnostic text truncated]").count(), 1);
        assert!(text.find("  repositoryQuery: active 1").unwrap() < 500);
        assert!(text.ends_with("\n[diagnostic text truncated]"));
        assert!(lane_in_report_text("Partial local troubleshooting", 0, 1, 0).is_none());
    }
}
