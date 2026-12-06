//! Versioned wire body for the authenticated Settings → About view.
//! No HTTP/permissions here. The recipe contains ordinary React host elements,
//! never raw HTML, browser code or a source of authorization.

use crate::about::{About, Item, UNLOCK_CLICKS, UNLOCK_WINDOW_MS, body};
use std::fmt::Write;

pub const PATH: &str = "/api/dashboard/views/settings-about";
pub const CONTENT_TYPE: &str = "application/json; charset=utf-8";
pub const MAX_BYTES: usize = 16_384;

/// Render only once normal application metadata is available. Revision binds
/// the result to the exact same Dashboard slices; never send browser state to
/// the service. The browser alone projects the released local unlock bit.
pub fn recipe(input: About<'_>) -> Option<String> {
    let revision = input.revision();
    if revision[0].is_empty()
        || revision[1].is_empty()
        || revision
            .iter()
            .any(|field| field.len() > 256 || field.chars().any(char::is_control))
    {
        return None;
    }
    let mut out = String::from(r#"{"schemaVersion":1,"revision":["#);
    list(&mut out, revision, string);
    write!(
        out,
        r#"],"buildGesture":[{UNLOCK_CLICKS},{UNLOCK_WINDOW_MS}],"body":["#
    )
    .unwrap();
    list(
        &mut out,
        body(About {
            developer_options_unlocked: false,
            ..input
        }),
        |out, item| write_item(out, &item),
    );
    out.push_str("]}");
    (out.len() <= MAX_BYTES).then_some(out)
}

fn write_item(out: &mut String, item: &Item) {
    match item {
        Item::Text(value) => string(out, value),
        Item::Element {
            tag,
            attrs,
            children,
        } => {
            out.push('[');
            string(out, tag);
            out.push_str(",[");
            list(out, attrs, |out, (name, value)| {
                out.push('[');
                string(out, name);
                out.push(',');
                string(out, value);
                out.push(']');
            });
            out.push_str("],[");
            list(out, children, write_item);
            out.push_str("]]");
        }
    }
}

fn list<T>(
    out: &mut String,
    values: impl IntoIterator<Item = T>,
    mut write: impl FnMut(&mut String, T),
) {
    for (index, value) in values.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write(out, value);
    }
}

fn string(out: &mut String, value: &str) {
    out.push('"');
    for scalar in value.chars() {
        match scalar {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r#"\\"#),
            '\u{0}'..='\u{1f}' => write!(out, "\\u{:04x}", u32::from(scalar)).unwrap(),
            // Keep this unambiguously JSON transport text, even if someone
            // later pastes it into an HTML example.
            '<' => out.push_str(r#"\u003c"#),
            '>' => out.push_str(r#"\u003e"#),
            '&' => out.push_str(r#"\u0026"#),
            scalar => out.push(scalar),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::about::Application;

    #[test]
    fn rejects_absent_or_unbounded_metadata_and_never_encodes_browser_unlock_state() {
        assert!(recipe(About::default()).is_none());
        let mut input = About {
            application: Application {
                name: "<safe> & \"quoted\"",
                version: "1.3.0",
                ..Application::default()
            },
            desktop_build: "native-id",
            runtime_build: "other-id",
            developer_options_unlocked: true,
        };
        let body = recipe(input).unwrap();
        assert!(body.contains(r#"\u003csafe\u003e \u0026 \"quoted\""#));
        assert!(!body.contains("<safe>"));
        assert!(body.contains(r#""buildGesture":[5,2500]"#));
        assert!(!body.contains("other-id"));
        assert!(!body.contains("Developer options unlocked"));
        input.desktop_build = "unexpected\ncontrol";
        assert!(recipe(input).is_none());
        let too_long = "x".repeat(257);
        input.desktop_build = &too_long;
        assert!(recipe(input).is_none());
    }
}
