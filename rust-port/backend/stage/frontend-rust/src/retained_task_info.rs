//! Existing retained Task info labels and layout. No task/session lookup,
//! status precedence, timestamp rules, copy controls, or platform authority.

pub const MAX_BYTES: usize = 1_536;

pub fn recipe() -> String {
    let value = concat!(
        r#"{"schemaVersion":1,"states":["completed","inactive","failed","cancelled"],"#,
        r#""layout":{"section":"task-detail-section","grid":"task-details-grid","outcome":"task-details-long-text"},"#,
        r#""copy":{"execution":"Execution","work":"Recorded work","outcome":"Outcome","project":"Project","#,
        r#""status":"Status","mode":"Mode","normal":"Normal task","started":"Started","ended":"Ended","#,
        r#""calls":"Tool calls","files":"Project files","support":"Support artifacts","failed":"Failed calls","#,
        r#""validation":"Validation"}}"#,
    );
    assert!(value.len() <= MAX_BYTES);
    value.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_closed_detail_presentation_with_no_action_or_classification_data() {
        let wire = recipe();
        assert!(wire.contains(r#""states":["completed","inactive","failed","cancelled"]"#));
        for label in ["Execution", "Recorded work", "Outcome"] {
            assert!(wire.contains(label), "{label}");
        }
        for forbidden in [
            "Copy",
            "Work ID",
            "inactivity_window",
            "completionKnown",
            "Tunnel ID",
            "/api/",
        ] {
            assert!(!wire.contains(forbidden), "{forbidden}");
        }
        assert!(wire.len() < MAX_BYTES);
    }
}
