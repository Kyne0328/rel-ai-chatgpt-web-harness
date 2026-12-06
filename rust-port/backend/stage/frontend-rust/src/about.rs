//! The released Settings → About route. The linked 1.3.0 Dashboard CSS is
//! unchanged; this renderer supplies its existing DOM/classes and navigation.
use std::fmt::Write;

pub const ROUTE: &str = "settings/about";
pub const UNLOCK_STORAGE_KEY: &str = "relai_developer_options_unlocked";
pub const UNLOCK_CHANGE_EVENT: &str = "relai:developer-options-change";

#[derive(Clone, Copy, Default)]
pub struct Application<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub developer_name: &'a str,
    pub developer_username: &'a str,
    pub developer_profile_url: &'a str,
    pub repository_url: &'a str,
    pub license: &'a str,
}

#[derive(Clone, Copy, Default)]
pub struct About<'a> {
    pub application: Application<'a>,
    /// Existing Dashboard desktopStatus.buildStatus.buildId.
    pub desktop_build: &'a str,
    /// Existing Dashboard runtime.buildIdentity.buildId.
    pub runtime_build: &'a str,
    pub developer_options_unlocked: bool,
}

/// This tracks the existing local click gesture only. It does not unlock a
/// backend permission or change browser storage on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnlockClicks {
    pub count: u8,
    pub started_at_ms: Option<i64>,
    pub unlocked: bool,
}

impl UnlockClicks {
    pub fn click(self, now_ms: i64) -> Self {
        if self.unlocked {
            return self;
        }
        let carry = self
            .started_at_ms
            .and_then(|start| now_ms.checked_sub(start))
            .is_some_and(|elapsed| (0..=UNLOCK_WINDOW_MS).contains(&elapsed));
        let count = if carry {
            self.count.saturating_add(1)
        } else {
            1
        };
        Self {
            count,
            started_at_ms: if carry {
                self.started_at_ms
            } else {
                Some(now_ms)
            },
            unlocked: count >= UNLOCK_CLICKS,
        }
    }
}

const SETTINGS_LINKS: [(&str, &str, &str); 5] = [
    ("preferences", "#settings", "Preferences"),
    ("connection", "#settings/connection", "Connection"),
    ("privacy", "#settings/privacy", "Privacy & data"),
    ("application", "#settings/application", "Application"),
    ("about", "#settings/about", "About"),
];

pub fn render(input: About<'_>) -> String {
    let mut html = String::with_capacity(4_500);
    html.push_str(r#"<div id="__settings-content" class="settings-content" data-settings-react="about"><nav class="settings-navigation" aria-label="Settings pages">"#);
    for (id, href, label) in SETTINGS_LINKS {
        write!(html, r#"<a href="{href}" data-settings-page="{id}""#).unwrap();
        if id == "about" {
            html.push_str(r#" aria-current="page""#);
        }
        html.push('>');
        escape(&mut html, label);
        html.push_str("</a>");
    }
    html.push_str("</nav>");
    for item in body(input) {
        append_html(&item, &mut html);
    }
    html.push_str("</div>");
    html
}

fn nonempty<'a>(value: &'a str, otherwise: &'a str) -> &'a str {
    if value.is_empty() { otherwise } else { value }
}

pub(crate) const UNLOCK_CLICKS: u8 = 5;
pub(crate) const UNLOCK_WINDOW_MS: i64 = 2_500;

impl<'a> About<'a> {
    pub(crate) fn build_id(self) -> &'a str {
        nonempty(self.desktop_build, self.runtime_build)
    }

    pub(crate) fn revision(self) -> [&'a str; 8] {
        let app = self.application;
        [
            app.name,
            app.version,
            app.developer_name,
            app.developer_username,
            app.developer_profile_url,
            app.repository_url,
            app.license,
            self.build_id(),
        ]
    }
}

pub(crate) enum Item {
    Text(String),
    Element {
        tag: &'static str,
        attrs: Vec<(&'static str, String)>,
        children: Vec<Self>,
    },
}

fn element<const A: usize>(
    tag: &'static str,
    attrs: [(&'static str, &str); A],
    children: Vec<Item>,
) -> Item {
    Item::Element {
        tag,
        attrs: attrs
            .into_iter()
            .map(|(key, value)| (key, value.into()))
            .collect(),
        children,
    }
}

fn text(value: impl Into<String>) -> Item {
    Item::Text(value.into())
}

fn labeled(tag: &'static str, label: &str) -> Item {
    element(tag, [], vec![text(label)])
}

pub(crate) fn body(input: About<'_>) -> Vec<Item> {
    let app = input.application;
    let build = nonempty(input.build_id(), "Development build");
    let product = element(
        "div",
        [("class", "about-product")],
        vec![element(
            "div",
            [],
            vec![
                labeled("h4", nonempty(app.name, "Rel.AI MCP")),
                element(
                    "p",
                    [],
                    vec![text(if app.version.is_empty() {
                        "Version: Unknown".into()
                    } else {
                        format!("Version: v{}", app.version)
                    })],
                ),
            ],
        )],
    );
    let (title, build_label) = if input.developer_options_unlocked {
        (
            "Developer options unlocked",
            format!("Build {build}. Developer options unlocked."),
        )
    } else {
        ("Build identifier", format!("Build {build}"))
    };
    let build = row(
        "Build",
        element(
            "button",
            [
                ("type", "button"),
                ("class", "about-build-trigger"),
                ("title", title),
                ("aria-label", &build_label),
            ],
            vec![text(build)],
        ),
    );

    let repository = Github::parse(app.repository_url);
    let developer = Github::parse(app.developer_profile_url);
    let mut application = vec![product, build];
    if !app.developer_name.is_empty() {
        let dev = if let Some(url) = developer {
            let aria = if app.developer_username.is_empty() {
                format!("{} on GitHub", app.developer_name)
            } else {
                format!(
                    "{} on GitHub (@{})",
                    app.developer_name, app.developer_username
                )
            };
            link(&url.href, app.developer_name, Some(&aria))
        } else {
            text(app.developer_name)
        };
        let mut byline = vec![dev];
        if !app.developer_username.is_empty() {
            byline.push(text(format!(" (@{})", app.developer_username)));
        }
        application.push(row("Developer", element("span", [DETAIL], byline)));
    }
    application.push(row(
        "Source code",
        match &repository {
            Some(url) => link(
                &url.href,
                url.label,
                Some(&format!("{} source code on GitHub", url.label)),
            ),
            None => element("span", [DETAIL], vec![text(app.repository_url)]),
        },
    ));

    let doc = |file, label| match repository.as_ref().and_then(Github::repository_path) {
        Some(path) => link(
            &format!("https://github.com/{path}/blob/main/{file}"),
            label,
            None,
        ),
        None => element("span", [DETAIL], vec![text(label)]),
    };
    vec![
        element(
            "div",
            [("class", "settings-header")],
            vec![labeled("h2", "About Rel.AI")],
        ),
        card("Application information", application),
        card(
            "Legal & privacy",
            vec![
                row("Privacy", doc("PRIVACY.md", "Privacy Policy")),
                row("Terms", doc("TERMS.md", "Terms of Use")),
                row("Security", doc("SECURITY.md", "Security Policy")),
                row(
                    "Licenses & notices",
                    element(
                        "span",
                        [DETAIL],
                        vec![
                            doc("LICENSE", nonempty(app.license, "License")),
                            text(" · "),
                            doc("THIRD_PARTY_NOTICES.md", "Third-party"),
                            text(" · "),
                            doc("NOTICE", "NOTICE"),
                        ],
                    ),
                ),
            ],
        ),
    ]
}

const DETAIL: (&str, &str) = ("class", "about-detail-value");

fn card(title: &str, content: Vec<Item>) -> Item {
    element(
        "section",
        [("class", "card")],
        vec![
            element("div", [("class", "card-head")], vec![labeled("h3", title)]),
            element("div", [("class", "card-body settings-panel-body")], content),
        ],
    )
}

fn row(title: &str, value: Item) -> Item {
    element(
        "div",
        [("class", "setting-row about-detail-row")],
        vec![
            element(
                "div",
                [("class", "setting-row-copy")],
                vec![labeled("strong", title)],
            ),
            value,
        ],
    )
}

fn link(href: &str, label: &str, aria: Option<&str>) -> Item {
    let mut node = element(
        "a",
        [
            ("class", "settings-external-link about-detail-value"),
            ("href", href),
            ("target", "_blank"),
            ("rel", "noopener noreferrer"),
        ],
        vec![text(label)],
    );
    if let (Item::Element { attrs, .. }, Some(aria)) = (&mut node, aria) {
        attrs.push(("aria-label", aria.into()));
    }
    node
}

fn append_html(item: &Item, out: &mut String) {
    match item {
        Item::Text(s) => escape(out, s),
        Item::Element {
            tag,
            attrs,
            children,
        } => {
            write!(out, "<{tag}").unwrap();
            for (key, value) in attrs {
                write!(out, " {key}=\"").unwrap();
                escape(out, value);
                out.push('"');
            }
            out.push('>');
            for child in children {
                append_html(child, out);
            }
            write!(out, "</{tag}>").unwrap();
        }
    }
}

fn escape(out: &mut String, value: &str) {
    for scalar in value.chars() {
        match scalar {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            scalar => out.push(scalar),
        }
    }
}

/// The installed About metadata uses ordinary GitHub profile/repository
/// paths. Unrecognized metadata stays plain text rather than widening the
/// set of external links. No I/O or broad URL parser is needed.
struct Github<'a> {
    href: String,
    label: &'a str,
}

impl<'a> Github<'a> {
    fn parse(value: &'a str) -> Option<Self> {
        let (scheme, rest) = value.trim().split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let (host, path) = rest.split_once('/')?;
        if !host.eq_ignore_ascii_case("github.com") && !host.eq_ignore_ascii_case("github.com:443")
        {
            return None;
        }
        let label = path.trim_end_matches('/');
        if label.is_empty()
            || path.len() > 240
            || path.starts_with('/')
            || label.split('/').any(|part| {
                part.is_empty()
                    || matches!(part, "." | "..")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            })
        {
            return None;
        }
        Some(Self {
            href: format!("https://github.com/{path}"),
            label,
        })
    }

    fn repository_path(&self) -> Option<&str> {
        let suffix = self
            .label
            .len()
            .checked_sub(4)
            .and_then(|start| self.label.as_bytes().get(start..));
        let path = if suffix.is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".git")) {
            self.label.get(..self.label.len() - 4)?
        } else {
            self.label
        };
        let (owner, repo) = path.split_once('/')?;
        (!owner.is_empty() && !repo.is_empty() && !repo.contains('/')).then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_released_navigation_and_escapes_nonlinks_and_build_metadata() {
        let html = render(About {
            application: Application {
                name: "<img>",
                repository_url: "https://github.com@elsewhere.invalid/<x>",
                developer_name: "dev'&<",
                developer_profile_url: "javascript:alert(1)",
                ..Application::default()
            },
            desktop_build: "a'\"<&",
            runtime_build: "not preferred build",
            developer_options_unlocked: true,
        });
        assert!(html.contains(
            r##"href="#settings/about" data-settings-page="about" aria-current="page""##
        ));
        assert!(html.contains("&lt;img&gt;"));
        assert!(html.contains("dev&#x27;&amp;&lt;"));
        assert!(html.contains("Build a&#x27;&quot;&lt;&amp;. Developer options unlocked."));
        assert!(html.contains("https://github.com@elsewhere.invalid/&lt;x&gt;"));
        assert!(!html.contains(r#"href="https://github.com@elsewhere.invalid"#));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains("not preferred build"));
    }

    #[test]
    fn existing_unlock_click_deadline_is_inclusive_and_does_not_automatically_unlock() {
        let four = UnlockClicks::default()
            .click(50)
            .click(250)
            .click(500)
            .click(1_000);
        assert!(!four.unlocked);
        assert_eq!(four.click(2_551).count, 1);
        assert_eq!(four.click(49).count, 1);
        let unlocked = four.click(2_550);
        assert!(unlocked.unlocked);
        assert_eq!(unlocked.click(22_000), unlocked);
    }
}
