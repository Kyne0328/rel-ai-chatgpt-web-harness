//! Existing retained Tasks scope and pagination presentation only. The
//! released controller continues to own all fetches, cursors and selection.

pub const MAX_BYTES: usize = 1_536;
pub const MAX_LOADED: usize = 10_000;
pub const MAX_WORKSPACE_UNITS: usize = 128;
pub const NARROW_PAGE: usize = 12;
pub const WIDE_PAGE: usize = 50;

pub fn recipe() -> String {
    let wire = format!(
        concat!(
            r#"{{"schemaVersion":1,"maxLoaded":{loaded},"maxWorkspaceUnits":{workspace},"pageSizes":[{narrow},{wide}],"#,
            r#""summary":{{"className":"sessions-summary-line","id":"task-search-scope","beforeCount":"Search and status filters apply to ","#,
            r#""one":" loaded task","many":" loaded tasks","inScope":" in ","more":" Load older tasks to search more retained history."}},"#,
            r#""footer":{{"className":"session-list-footer","buttonClass":"secondary",""#,
            r#"oneHidden":" older task hidden","manyHidden":" older tasks hidden","moreKnown":"More retained task history is available","#,
            r#""check":"Check for older retained tasks","loading":"Loading…","show":"Show ","more":" more","load":"Load older tasks"}}}}"#,
        ),
        loaded = MAX_LOADED,
        workspace = MAX_WORKSPACE_UNITS,
        narrow = NARROW_PAGE,
        wide = WIDE_PAGE,
    );
    assert!(wire.len() <= MAX_BYTES);
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_matches_release_copy_and_distinguishes_reveal_vs_load() {
        let wire = recipe();
        assert!(wire.len() < MAX_BYTES);
        assert!(wire.contains(r#""pageSizes":[12,50]"#));
        assert!(wire.contains(r#""check":"Check for older retained tasks""#));
        assert!(wire.contains(r#""load":"Load older tasks""#));
        assert!(wire.contains(r#""loading":"Loading…""#));
        for out_of_scope in ["http", "/api/", "cursor", "taskId", "execute", "complete"] {
            assert!(!wire.contains(out_of_scope));
        }
    }
}
