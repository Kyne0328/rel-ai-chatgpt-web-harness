//! The authenticated Dashboard catalog is static across profiles. Only data
//! used to identify, describe and filter the installed tools leaves Rust.
use super::{Checked, Dashboard, Route, ServiceSupervisor, Unavailable};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

// Same bound as the packaged catalog, plus sendJson's trailing LF.
pub(super) const BODY_LIMIT: usize = 64 * 1024 + 1;

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct CatalogTool {
    name: String,
    title: String,
    description: String,
    capabilities: Vec<String>,
}

impl ServiceSupervisor {
    pub fn tool_catalog(&mut self, state: &Path) -> Checked<Vec<CatalogTool>> {
        let session = Dashboard::login(self, state)?;
        let (_, body) = session
            .owner
            .exchange(self, Route::Tools(&session.cookie))?;
        let catalog = project(&body)?;
        session.reauthorize(self, state)?;
        session.owner.check(self)?;
        Ok(catalog)
    }
}

fn display(value: &Value, limit: usize) -> Checked<&str> {
    value
        .as_str()
        .filter(|s| {
            !s.trim().is_empty()
                && s.encode_utf16().count() <= limit
                && !s.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
        })
        .ok_or(Unavailable)
}

fn project(body: &Value) -> Checked<Vec<CatalogTool>> {
    let rows = body
        .as_array()
        .filter(|rows| (1..=64).contains(&rows.len()))
        .ok_or(Unavailable)?;
    let mut names = BTreeSet::new();
    let mut tools = Vec::with_capacity(rows.len());
    for row in rows {
        let name = display(&row["name"], 64)?;
        let suffix = name.strip_prefix("relai_").ok_or(Unavailable)?;
        if !suffix.starts_with(|c: char| c.is_ascii_lowercase())
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || !names.insert(name)
            || row["state"] != "active"
        {
            return Err(Unavailable);
        }
        let mut capabilities = Vec::new();
        let tags = row["capabilities"]
            .as_array()
            .filter(|tags| (1..=8).contains(&tags.len()))
            .ok_or(Unavailable)?;
        for tag in tags {
            let label = tag.as_str().ok_or(Unavailable)?;
            if !matches!(
                label,
                "inspect"
                    | "edit"
                    | "execute"
                    | "workflow"
                    | "review"
                    | "validate"
                    | "git"
                    | "recover"
            ) || capabilities.iter().any(|prior| prior == label)
            {
                return Err(Unavailable);
            }
            capabilities.push(label.to_owned());
        }
        tools.push(CatalogTool {
            name: name.to_owned(),
            title: display(&row["title"], 96)?.to_owned(),
            description: display(&row["description"], 512)?.to_owned(),
            capabilities,
        });
    }
    Ok(tools)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_cookie_catalog_accepts_an_array() {
        let sid = "z".repeat(43);
        let route = Route::Tools(&sid);
        assert!(route.body().is_none());
        assert_eq!(
            route.encode(1234).unwrap(),
            format!(
                "GET /api/tools HTTP/1.1\r\nCookie: relai_dashboard_session={sid}\r\nHost: 127.0.0.1:1234\r\nConnection: close\r\n\r\n"
            )
        );
        let response = |body: &str| {
            format!(
                "HTTP/1.1 200 OK\r\nSet-Cookie: relai_dashboard_session={sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let array = response("[{}]\n");
        assert!(route.decode(array.as_bytes(), Unavailable).is_ok());
        for bad in [
            response(r#"{"ok":true,"tools":[]}"#),
            response(&format!("[{}]", " ".repeat(BODY_LIMIT))),
            array.replace(&sid, &"y".repeat(43)),
            array.replace("200 OK", "401 Unauthorized"),
            array.replace("200 OK", "302 Found"),
            array.replace("Content-Type:", "Content-Encoding: gzip\r\nContent-Type:"),
            array.replace(
                "Content-Length:",
                "Transfer-Encoding: chunked\r\nContent-Length:",
            ),
        ] {
            assert!(route.decode(bad.as_bytes(), Unavailable).is_err());
        }
        let payload = json!({});
        for other in [
            Route::Projects(&sid),
            Route::Tasks(&sid, None),
            Route::TaskChanges(&sid, "id"),
            Route::Telemetry(&sid, None),
            Route::Telemetry(&sid, Some(&payload)),
            Route::Save(&sid, &payload),
            Route::Control(&sid, &payload),
        ] {
            assert!(other.decode(array.as_bytes(), Unavailable).is_err());
            assert!(
                other
                    .decode(response(r#"{"ok":true}"#).as_bytes(), Unavailable)
                    .is_ok()
            );
        }
    }

    #[test]
    fn catalog_projects_display_fields_only_and_rejects_malformed_rows() {
        let mut row = json!({"name":"relai_read","title":"Read","description":"Read a file.","capabilities":["inspect"]});
        let expected = json!([row]);
        row["state"] = json!("active");
        row["actions"] = json!([{"private":{"token":"hidden"}}]);
        row["parameters"] = json!(["hidden"]);
        row["schema"] = json!({"root":"/private"});
        assert_eq!(
            serde_json::to_value(project(&json!([row])).unwrap()).unwrap(),
            expected
        );
        for bad in [
            json!({}),
            json!([]),
            json!([row, row]),
            Value::Array(vec![row.clone(); 65]),
        ] {
            assert!(project(&bad).is_err());
        }
        for (key, value) in [
            ("name", json!("relai_../read")),
            ("name", json!("relai_".to_owned() + &"a".repeat(59))),
            ("title", json!("x".repeat(97))),
            ("description", json!("x".repeat(513))),
            ("state", json!("unknown")),
            ("title", json!("\u{202e}hidden")),
            ("description", json!("text\nsecret")),
            ("description", json!({"token":"hidden"})),
            ("capabilities", json!([])),
            ("capabilities", json!(["inspect", "inspect"])),
            ("capabilities", json!(["unsupported"])),
            ("capabilities", json!([{"token":"private"}])),
        ] {
            let mut changed = row.clone();
            changed[key] = value;
            assert!(project(&json!([changed])).is_err());
        }
    }
}
