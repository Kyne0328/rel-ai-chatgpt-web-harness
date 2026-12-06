//! Released Overview plan heading, count and static checklist. No plan
//! generation, action, runtime observation, detail content or data access.

pub const MAX_BYTES: usize = 1_536;

pub fn recipe() -> String {
    let value = concat!(
        r#"{"schemaVersion":1,"limit":50,"tasks":["completed","inactive","failed","cancelled"],"#,
        r#""steps":[["pending","Pending","circle",false],["completed","Completed","check",true],"#,
        r#"["skipped","Skipped","minimize",true],["blocked","Blocked","warning",false]],"#,
        r#""layout":{"section":"task-detail-section task-plan-section","heading":"task-detail-heading","list":"task-plan-list","#,
        r#""row":"task-plan-step","expanded":"is-expanded","marker":"task-plan-marker","copy":"task-plan-copy","header":"task-plan-header"},"#,
        r#""copy":{"heading":"Plan","divider":"/","of":" of ","resolved":" steps resolved"}}"#,
    );
    assert!(value.len() <= MAX_BYTES);
    value.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_count_is_only_completed_and_skipped_in_retained_layout() {
        let wire = recipe();
        assert!(wire.contains(r#"["completed","Completed","check",true]"#));
        assert!(wire.contains(r#"["skipped","Skipped","minimize",true]"#));
        assert_eq!(wire.matches(",true]").count(), 2);
        for omitted in [
            "in_progress",
            "waiting for a plan",
            "aria-controls",
            "/api/",
            "Goal",
        ] {
            assert!(!wire.contains(omitted), "{omitted}");
        }
    }
}
