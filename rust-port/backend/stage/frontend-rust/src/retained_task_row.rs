//! Existing retained Tasks row layout. This recipe uses the existing status,
//! timestamp, selection, and file/call projections without reclassifying them.

pub const MAX_BYTES: usize = 1_536;

pub fn recipe() -> String {
    let wire = concat!(
        r#"{"schemaVersion":1,"states":["completed","inactive","failed","cancelled"],"#,
        r#""layout":{"row":"task-row","selected":"is-selected","status":"task-row-status","#,
        r#""main":"task-row-main","meta":"task-row-meta","time":"task-row-time"},"#,
        r#""copy":{"separator":" · ","unknownCalls":"Tool calls not recorded","callOne":" tool call","callMany":" tool calls","#,
        r#""fileOne":" project file","fileMany":" project files"}}"#,
    );
    assert!(wire.len() <= MAX_BYTES);
    wire.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retained_states_admitted_without_defining_status_or_time_rules() {
        let wire = recipe();
        assert!(wire.contains(r#""states":["completed","inactive","failed","cancelled"]"#));
        for forbidden in [
            "inactivity_window",
            "completionKnown",
            "running",
            "data-clock",
            "token",
            "/api/",
            "commands",
        ] {
            assert!(!wire.contains(forbidden), "{forbidden}");
        }
        assert!(wire.len() < MAX_BYTES);
    }
}
