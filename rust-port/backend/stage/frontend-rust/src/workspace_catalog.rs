//! The existing Projects toolbar and catalog layout, not the project records,
//! access rules, readiness calculation or any authorizing action.

pub const MAX_WIRE_BYTES: usize = 1_024;
pub const ROW_LIMIT: usize = 256;
pub const ALIAS_LIMIT: usize = 128;

pub fn recipe() -> String {
    let wire = format!(
        concat!(
            r#"{{"schemaVersion":1,"rowLimit":{row},"aliasLimit":{alias},"order":"selected-first-stable","#,
            r#""toolbar":{{"outer":"feature-toolbar workspace-toolbar","actions":"section-head-actions","#,
            r#""chip":"buttonlike secondary compact-button workspace-focus-chip","count":"feature-count","#,
            r##""clearHref":"#workspaces","clearTitle":"Show all projects","ariaPrefix":"Clear selected project filter: ","##,
            r#""singular":" project","plural":" projects"}},"grid":"workspace-grid workspace-grid-detailed"}}"#
        ),
        row = ROW_LIMIT,
        alias = ALIAS_LIMIT,
    );
    assert!(wire.len() <= MAX_WIRE_BYTES);
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_is_bounded_and_describes_no_project_state_or_action() {
        let wire = recipe();
        assert!(wire.len() < MAX_WIRE_BYTES);
        assert!(wire.contains(r#""order":"selected-first-stable""#));
        assert!(wire.contains(r##""clearHref":"#workspaces""##));
        for forbidden in [
            "ready", "path", "token", "http", "/api/", "create", "delete",
        ] {
            assert!(!wire.contains(forbidden), "{forbidden}");
        }
    }
}
