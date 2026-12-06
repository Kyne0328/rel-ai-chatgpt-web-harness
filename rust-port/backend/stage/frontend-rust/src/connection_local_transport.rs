//! Released Settings → Connection details → Local Rel.AI service.
//! Only the proven local running/stopped display; no auth or transport action.

pub const MAX_BYTES: usize = 1_100;

pub fn recipe() -> String {
    let definition = concat!(
        r#"{"schemaVersion":1,"title":"Local Rel.AI service","layout":{"card":"connection-path-step","#,
        r#""header":"connection-layer-card-head","dot":"connection-layer-dot","status":"connection-layer-state"},"#,
        r#""states":{"stopped":{"label":"Stopped","tone":"warn","description":"The local Rel.AI service is stopped."},"#,
        r#""running":{"label":"Running","tone":"ok","description":"The local Rel.AI service is running only on this computer."}}}"#
    );
    assert!(definition.len() <= MAX_BYTES);
    definition.into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn card_is_local_read_only_and_identifies_no_endpoint_or_credential() {
        let value = super::recipe();
        assert!(value.contains("running only on this computer"));
        assert!(value.contains("The local Rel.AI service is stopped."));
        for absent in [
            "http",
            "mcpUrl",
            "Connect ChatGPT",
            "token",
            "profile",
            "href",
        ] {
            assert!(!value.contains(absent), "{absent}");
        }
    }
}
