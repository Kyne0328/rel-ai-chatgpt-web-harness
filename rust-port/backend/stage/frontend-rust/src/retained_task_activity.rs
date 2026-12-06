//! Existing selected-task Recent activity shell and empty state. No event
//! link, cursor, command output, route, or session authorization lives here.

pub const MAX_BYTES: usize = 1_536;

pub fn recipe() -> String {
    let value = concat!(
        r#"{"schemaVersion":1,"maxRows":2000,"pageLimit":200,"states":["completed","inactive","failed","cancelled"],"#,
        r#""layout":{"section":"task-detail-section task-activity-summary","heading":"task-detail-heading","list":"task-event-scroll","empty":"task-detail-note"},"#,
        r#""copy":{"title":"Recent activity","list":"Recent task activity","empty":"No activity recorded."}}"#,
    );
    assert!(value.len() <= MAX_BYTES);
    value.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_activity_shell_defines_no_bookmarks_or_paging_actions() {
        let wire = recipe();
        assert!(wire.contains("No activity recorded."));
        for forbidden in [
            "#/activity",
            "/api/",
            "nextCursor",
            "eventId",
            "href",
            "Loading",
            "running",
        ] {
            assert!(!wire.contains(forbidden), "{forbidden}");
        }
        assert!(wire.len() < MAX_BYTES);
    }
}
