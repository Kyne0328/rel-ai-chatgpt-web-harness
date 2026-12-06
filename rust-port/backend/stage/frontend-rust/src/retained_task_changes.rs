//! The original selected Changes file explorer for an authorized retained
//! unverified list. No route, diff, file contents or control is owned here.

pub const MAX_BYTES: usize = 1_536;

pub fn recipe() -> String {
    let json = concat!(
        r#"{"schemaVersion":1,"states":{"completed":"Completed","failed":"Failed","cancelled":"Cancelled"},"maxRows":200,"maxPathBytes":240,"#,
        r#""layout":{"explorer":"code-explorer","heading":"code-explorer-head","list":"code-file-list","tree":"code-file-tree","empty":"code-file-empty","meta":"code-workspace-meta"},"#,
        r#""copy":{"explorer":"Changed task files","heading":"Changed files","recorded":"Recorded task files · original diffs unverified","partial":"Partial file list","empty":"No matching changed files.","partialEmpty":"No matches in the available file list."},"#,
        r#""recorded":{"code":"?","label":"Recorded file (diff unverified)","tone":"neutral","historyMode":"unavailable"}}"#
    );
    assert!(json.len() <= MAX_BYTES);
    json.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_static_recipe_preserves_list_scope_and_unverified_language() {
        let receipt = recipe();
        assert!(receipt.contains("Recorded task files · original diffs unverified"));
        assert!(receipt.contains("No matches in the available file list."));
        for forbidden in [
            "/api/",
            "href",
            "onClick",
            "owner",
            "Copy",
            "Git baseline verified",
            "baseContent",
            "filePath",
        ] {
            assert!(!receipt.contains(forbidden), "{forbidden}");
        }
        assert!(receipt.len() < MAX_BYTES);
    }
}
