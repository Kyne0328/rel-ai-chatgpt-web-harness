//! Rel.AI MCP 1.3.0 changelog parser. Inputs come exclusively from the caller.
//! This module never discovers or opens a file and does not look up releases.
use serde::{Serialize, Serializer, ser::SerializeStruct};

#[derive(Debug)]
struct Section {
    title: String,
    bullets: Vec<String>,
}
impl Serialize for Section {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Section", 2)?;
        out.serialize_field("title", &self.title)?;
        out.serialize_field("bullets", &self.bullets)?;
        out.end()
    }
}

#[derive(Debug)]
struct Release {
    version: String,
    date: String,
    headline: String,
    bullets: Vec<String>,
    sections: Vec<Section>,
}
impl Serialize for Release {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Release", 5)?;
        out.serialize_field("version", &self.version)?;
        out.serialize_field("date", &self.date)?;
        out.serialize_field("headline", &self.headline)?;
        out.serialize_field("bullets", &self.bullets)?;
        out.serialize_field("sections", &self.sections)?;
        out.end()
    }
}

/// Serialized field order matches JavaScript's object construction. A fallback
/// omits date/sections rather than inventing empty values for them.
#[derive(Debug)]
pub struct DashboardReleaseNotes(Result<Release, String>);
impl Serialize for DashboardReleaseNotes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Ok(r) => {
                let mut out = serializer.serialize_struct("DashboardReleaseNotes", 6)?;
                out.serialize_field("version", &r.version)?;
                out.serialize_field("date", &r.date)?;
                out.serialize_field("headline", &r.headline)?;
                out.serialize_field("bullets", &r.bullets)?;
                out.serialize_field("sections", &r.sections)?;
                out.serialize_field("releases", &std::slice::from_ref(r))?;
                out.end()
            }
            Err(v) => {
                let mut out = serializer.serialize_struct("DashboardReleaseNotes", 4)?;
                out.serialize_field("version", v)?;
                out.serialize_field("headline", "See CHANGELOG.md for the latest changes.")?;
                out.serialize_field("bullets", &[] as &[String])?;
                out.serialize_field("releases", &[] as &[Release])?;
                out.end()
            }
        }
    }
}

fn trim_js(s: &str) -> &str {
    // ECMAScript WhiteSpace + LineTerminator. Unlike Rust trim(), includes
    // BOM and excludes NEXT LINE (U+0085).
    s.trim_matches(|c| {
        matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
    })
}

fn parse_heading(line: &str) -> Option<(&str, &str)> {
    let (version, rest) = line.strip_prefix("## [")?.split_once(']')?;
    let rest = trim_js(rest);
    let date = rest.strip_prefix(['—', '–', '-']).map_or(rest, trim_js);
    Some((trim_js(version), date))
}

fn replace_delimited(mut s: &str, marker: &str) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some((before, tail)) = s.split_once(marker) {
        let Some((inner, after)) = tail.split_once(marker) else {
            break;
        };
        out.push_str(before);
        out.push_str(inner);
        s = after;
    }
    out.push_str(s);
    out
}

fn replace_links(mut s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some((before, label)) = s.split_once('[') {
        out.push_str(before);
        if let Some((text, url)) = label.split_once(']')
            && let Some((_, after)) = url.strip_prefix('(').and_then(|url| url.split_once(')'))
        {
            out.push_str(text);
            s = after;
        } else {
            out.push('[');
            s = label;
        }
    }
    out.push_str(s);
    out
}

fn boundary(b: Option<&u8>) -> bool {
    matches!(b, None | Some(b' ' | b'\t' | b'\n' | b'\r'))
}
fn strip_underscores(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut index = 0;
    while let Some(offset) = s[index..].find('_') {
        let start = index + offset;
        out.push_str(&s[index..start]);
        if boundary(start.checked_sub(1).and_then(|i| s.as_bytes().get(i)))
            && let Some(relative) = s[start + 1..].find('_')
        {
            let end = start + 1 + relative;
            if end > start + 1 && boundary(s.as_bytes().get(end + 1)) {
                out.push_str(&s[start + 1..end]);
                index = end + 1;
                continue;
            }
        }
        out.push('_');
        index = start + 1;
    }
    out.push_str(&s[index..]);
    out
}

fn strip_markdown(s: &str) -> String {
    let links = replace_links(s);
    let code = replace_delimited(&links, "`");
    let bold = replace_delimited(&code, "**");
    let italic = replace_delimited(&bold, "*");
    trim_js(&strip_underscores(&italic)).to_owned()
}

pub fn dashboard_release_notes(
    markdown: Option<&str>,
    package_version: &str,
) -> DashboardReleaseNotes {
    fn parse(md: &str, version: &str) -> Option<Release> {
        // LF separates lines, with a single optional CR. A lone CR is not a break.
        let mut lines = md.lines();
        let (_, date) = lines
            .by_ref()
            .find_map(|line| parse_heading(line).filter(|(v, _)| *v == version && !v.is_empty()))?;
        let mut preamble = Vec::new();
        let mut sections = Vec::<Section>::new();
        for line in lines {
            if parse_heading(line).is_some() {
                break;
            }
            if let Some(title) = line.strip_prefix("### ") {
                sections.push(Section {
                    title: strip_markdown(title),
                    bullets: Vec::new(),
                });
            } else if let Some(text) = line.strip_prefix("- ") {
                let bullet = strip_markdown(text);
                if !bullet.is_empty() {
                    match sections.last_mut() {
                        Some(section) => section.bullets.push(bullet),
                        None => preamble.push(bullet),
                    }
                }
            }
        }
        let headline = sections
            .first()
            .map(|s| s.title.as_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("Version {version}"), str::to_owned);
        sections.retain(|s| !s.title.is_empty() || !s.bullets.is_empty());
        if !preamble.is_empty() {
            sections.insert(
                0,
                Section {
                    title: String::new(),
                    bullets: preamble,
                },
            );
        }
        let bullets = sections
            .iter()
            .flat_map(|s| &s.bullets)
            .take(6)
            .cloned()
            .collect();
        Some(Release {
            version: version.to_owned(),
            date: date.to_owned(),
            headline,
            bullets,
            sections,
        })
    }
    DashboardReleaseNotes(
        markdown
            .and_then(|md| parse(md, package_version))
            .ok_or_else(|| package_version.to_owned()),
    )
}
