//! Configured workspace metadata; an exact Read grant filters this catalog.
use crate::workspace;
use serde_json::{Value, json};

pub const URI: &str = "relai://server/workspaces";

pub fn resource() -> Value {
    json!({
        "uri": URI, "name": "Rel.AI MCP Workspaces",
        "description": "Configured and managed workspace aliases with safe metadata.",
        "mimeType": "application/json",
    })
}

// Match the tagged default en-US collation for its configured ASCII alias
// alphabet only. These keys sort display rows after resolution, never requests
// or eligible aliases. Prior display order is retained outside that alphabet.
pub fn sort_release_stdio_workspace_rows(rows: &mut [Value]) {
    fn primary(byte: u8) -> u8 {
        match byte {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other.to_ascii_lowercase(),
        }
    }

    if !rows.iter().all(|row| {
        row["alias"].as_str().is_some_and(|alias| {
            (1..=80).contains(&alias.len())
                && alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
    }) {
        return;
    }
    rows.sort_by(|left, right| {
        let l = left["alias"].as_str().expect("checked workspace alias");
        let r = right["alias"].as_str().expect("checked workspace alias");
        l.bytes()
            .map(primary)
            .cmp(r.bytes().map(primary))
            // The lower-case form precedes the upper-case form at each first
            // case-only difference, after the entire primary comparison.
            .then_with(|| r.cmp(l))
    });
}

pub fn read(cfg: &Value, scoped_alias: Option<&str>, sort_release: bool) -> Result<Value, String> {
    let mut aliases: Vec<_> = cfg["workspaces"]
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.keys().cloned())
        .collect();
    if let Some(alias) = scoped_alias {
        aliases.retain(|key| key == alias);
    }
    workspace::alias_sort(&mut aliases);
    let mut entries = Vec::with_capacity(aliases.len());
    for alias in aliases {
        let w = workspace::resolve(cfg, &alias).map_err(|cause| {
            cause.as_json()["message"]
                .as_str()
                .unwrap_or("Configured workspace unavailable")
                .to_owned()
        })?;
        entries.push(
            json!({"alias":w.alias,"path":w.root,"repoSlug":w.repo_slug,"context":w.context}),
        );
    }
    if sort_release && scoped_alias.is_none() {
        sort_release_stdio_workspace_rows(&mut entries);
    }
    let mut text = serde_json::to_string_pretty(
        &json!({"ok":true,"count":entries.len(),"workspaces":entries}),
    )
    .expect("valid JSON");
    text.push('\n');
    Ok(json!({"contents":[{"uri":URI,"mimeType":"application/json","text":text}]}))
}
