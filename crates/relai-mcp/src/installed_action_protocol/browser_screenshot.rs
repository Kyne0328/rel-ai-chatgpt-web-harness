//! Browser Screenshot observes one already attributed Playwright tab.
//! The service never sends a tab/session identity or image bytes to Rust.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
    ui_stop::{ScreenshotAck, round_trip, screenshot_projection},
};
use crate::live_read::LiveReadProfile;
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    full_page: bool,
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_screenshot(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "screenshot"
            || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work,
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    // The original authenticated Work turn remains the only writer.
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                    {
                        return Err(DENIED);
                    }
                    channel.started()?;
                    channel.browser_screenshot(&scope.workspace, scope.full_page)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    browser_screenshot: ScreenshotAck,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    full_page: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "browserScreenshotRequest":{"ordinal":0,"fullPage":full_page}});
    let reply: Host = round_trip(input, output, &frame, DENIED)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(DENIED);
    }
    screenshot_projection(alias, full_page, reply.browser_screenshot, DENIED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn capture(full_page: bool, key: &str, facts: &Value, id: &str) -> ActionResult {
        let mut output = Vec::new();
        let reply = json!({"version":VERSION,"requestId":id,(key):facts});
        let result = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "png",
            "work",
            full_page,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"png","browserScreenshotRequest":{"ordinal":0,"fullPage":full_page}})
        );
        result
    }

    #[test]
    fn projects_png_for_only_the_matched_browser_turn() {
        let facts = json!({"ordinal":0,"fullPage":true,"bytes":4194304,"width":800,
            "height":1400,"viewportWidth":800,"viewportHeight":600});
        assert_eq!(
            capture(true, "browserScreenshot", &facts, "png").unwrap(),
            json!({"ok":true,"workspace":"work","action":"screenshot",
                "viewport":{"width":800,"height":600},
                "image":{"mimeType":"image/png","bytes":4194304,"width":800,"height":1400,"fullPage":true}})
        );
        assert!(capture(false, "browserScreenshot", &facts, "png").is_err());
        assert!(capture(true, "browserScreenshot", &facts, "other").is_err());
        assert!(capture(true, "uiScreenshot", &facts, "png").is_err());
        for (field, invalid) in [
            ("ordinal", json!(1)),
            ("bytes", json!(4194305)),
            ("height", json!(0)),
            ("data", json!("inert")),
            ("sessionId", json!("inert")),
        ] {
            let mut invalid_facts = facts.clone();
            invalid_facts[field] = invalid;
            assert!(capture(true, "browserScreenshot", &invalid_facts, "png").is_err());
        }
    }
}
