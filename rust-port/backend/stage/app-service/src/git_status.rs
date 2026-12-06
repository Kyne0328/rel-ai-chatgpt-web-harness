use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub branch_raw: String,
    pub branch: Option<String>,
    pub ahead_behind: Option<(u64, u64)>,
    pub unborn: bool,
    pub head: Option<String>,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub original: Option<String>,
    pub index: char,
    pub worktree: char,
}

impl Entry {
    fn untracked(&self) -> bool {
        self.index == '?' && self.worktree == '?'
    }
    fn opaque(&self) -> bool {
        self.untracked() && self.path.ends_with('/')
    }
    pub fn raw(&self) -> String {
        if let Some(source) = &self.original {
            format!("{}{} {source} -> {}", self.index, self.worktree, self.path)
        } else {
            format!("{}{} {}", self.index, self.worktree, self.path)
        }
    }
    pub fn affected_paths(&self) -> Vec<&str> {
        if self.path.ends_with('/') {
            return vec![];
        }
        let mut result = vec![self.path.as_str()];
        if let Some(source) = &self.original
            && (self.index == 'R' || self.worktree == 'R')
            && *source != self.path
        {
            result.push(source);
        }
        result
    }
}

fn count<T: std::str::FromStr>(s: &str) -> Option<T> {
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn branch(line: &str, status: &mut GitStatus) {
    status.branch_raw = line.to_owned();
    let text = line.strip_prefix("##").unwrap_or(line).trim();
    let unpublished = ["No commits yet on ", "Initial commit on "]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix));
    status.unborn = unpublished.is_some();
    let name = unpublished
        .unwrap_or(text)
        .split("...")
        .next()
        .unwrap_or("")
        .trim();
    status.branch = (!name.is_empty()).then(|| name.into());
    let ahead = text
        .match_indices("ahead ")
        .find_map(|(i, _)| count(&text[i + 6..]));
    let behind = text
        .match_indices("behind ")
        .find_map(|(i, _)| count(&text[i + 7..]));
    status.ahead_behind = if status.unborn || (ahead.is_none() && behind.is_none()) {
        None
    } else {
        Some((ahead.unwrap_or(0), behind.unwrap_or(0)))
    };
}

fn v1(records: impl IntoIterator<Item = String>) -> GitStatus {
    let mut records = records.into_iter();
    let mut status = GitStatus::default();
    while let Some(record) = records.next() {
        if record.starts_with("## ") {
            branch(&record, &mut status);
            continue;
        }
        let mut chars = record.chars();
        let Some(index) = chars.next() else {
            continue;
        };
        let Some(worktree) = chars.next() else {
            continue;
        };
        chars.next();
        let path = chars.as_str();
        if path.is_empty() {
            continue;
        }
        let original = if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
            records.next().filter(|s| !s.is_empty())
        } else {
            None
        };
        status.entries.push(Entry {
            path: path.into(),
            original,
            index,
            worktree,
        });
    }
    status
}

fn v2(text: &str) -> Result<GitStatus, &'static str> {
    let mut head = None;
    let mut name = "";
    let mut upstream = "";
    let mut ahead = 0u64;
    let mut behind = 0u64;
    let mut output = Vec::new();
    let mut records = text.split('\0');
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        } else if let Some(value) = record.strip_prefix("# branch.oid ") {
            if value == "(initial)" {
                head = Some(String::new());
            } else if (40..=64).contains(&value.len())
                && value.bytes().all(|c| c.is_ascii_hexdigit())
            {
                head = Some(value.to_owned());
            } else {
                return Err("Invalid Git status HEAD.");
            }
        } else if let Some(value) = record.strip_prefix("# branch.head ") {
            name = if value == "(detached)" {
                "HEAD (no branch)"
            } else {
                value
            };
        } else if let Some(value) = record.strip_prefix("# branch.upstream ") {
            upstream = value;
        } else if let Some(value) = record.strip_prefix("# branch.ab +") {
            let error = "Invalid Git status ahead/behind counts.";
            let (l, r) = value.split_once(" -").ok_or(error)?;
            if !l.bytes().chain(r.bytes()).all(|b| b.is_ascii_digit()) {
                return Err(error);
            }
            ahead = l.parse().map_err(|_| error)?;
            behind = r.parse().map_err(|_| error)?;
        } else if record.starts_with("# branch.ab ") {
            return Err("Invalid Git status ahead/behind counts.");
        } else if record.starts_with("# ") {
            continue;
        } else if let Some(path) = record.strip_prefix("? ") {
            output.push(format!("?? {path}"));
        } else if let Some(path) = record.strip_prefix("! ") {
            output.push(format!("!! {path}"));
        } else {
            let parts = match record.as_bytes().first() {
                Some(b'1') => 9,
                Some(b'2') => 10,
                Some(b'u') => 11,
                _ => return Err("Invalid Git status entry."),
            };
            let fields: Vec<_> = record.splitn(parts, ' ').collect();
            if fields.len() != parts
                || fields[0].len() != 1
                || fields[1].chars().count() != 2
                || fields[1..parts - 1]
                    .iter()
                    .any(|word| word.is_empty() || word.chars().any(char::is_whitespace))
                || fields[parts - 1].is_empty()
            {
                return Err("Invalid Git status entry.");
            }
            output.push(format!(
                "{} {}",
                fields[1].replace('.', " "),
                fields[parts - 1]
            ));
            if fields[0] == "2" {
                let source = records
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or("Git rename/copy status is missing its source path.")?;
                output.push(source.to_owned());
            }
        }
    }
    let raw = if name.is_empty() {
        None
    } else if head.as_deref() == Some("") {
        Some(format!("## No commits yet on {name}"))
    } else {
        let mut out = format!("## {name}");
        if !upstream.is_empty() {
            out.push_str("...");
            out.push_str(upstream);
        }
        let mut counts = Vec::new();
        if ahead > 0 {
            counts.push(format!("ahead {ahead}"));
        }
        if behind > 0 {
            counts.push(format!("behind {behind}"));
        }
        if !counts.is_empty() {
            out.push_str(&format!(" [{}]", counts.join(", ")));
        }
        Some(out)
    };
    let mut result = v1(raw.into_iter().chain(output));
    result.head = head;
    Ok(result)
}

pub fn parse(text: &str) -> Result<GitStatus, &'static str> {
    let b = text.as_bytes();
    if b.len() >= 2 && b[1] == b' ' && b"#12u?!".contains(&b[0]) {
        v2(text)
    } else {
        Ok(v1(text.split('\0').map(str::to_owned)))
    }
}

impl GitStatus {
    pub fn as_json(&self) -> Value {
        let entries: Vec<Value> = self.entries.iter().map(|entry| {
            let mut item = json!({"path":entry.path,"indexStatus":entry.index,"worktreeStatus":entry.worktree,"untracked":entry.untracked(),"raw":entry.raw()});
            if let Some(original) = &entry.original { item["originalPath"] = json!(original); }
            if entry.opaque() { item["opaqueDirectory"] = json!(true); }
            item
        }).collect();
        let mut value = json!({"branchRaw":self.branch_raw,"branch":self.branch,"aheadBehind":self.ahead_behind.map(|(a,b)| json!({"ahead":a,"behind":b})),"unborn":self.unborn,"entries":entries});
        if let Some(head) = &self.head {
            value["repositoryHead"] = json!(head);
        }
        value
    }
    pub fn format_lines(&self) -> String {
        let mut rendered = String::new();
        if !self.branch_raw.is_empty() {
            rendered.push_str(&self.branch_raw);
            rendered.push('\n');
        }
        for entry in &self.entries {
            rendered.push_str(&entry.raw());
            rendered.push('\n');
        }
        rendered
    }
    pub fn mutation_map(&self) -> HashMap<&str, String> {
        let mut map = HashMap::new();
        for entry in &self.entries {
            if entry.opaque() {
                continue;
            }
            map.insert(
                entry.path.as_str(),
                format!("{}{}", entry.index, entry.worktree),
            );
            if let Some(path) = &entry.original
                && (entry.index == 'R' || entry.worktree == 'R')
            {
                map.insert(
                    path.as_str(),
                    format!(
                        "{}{}",
                        if entry.index == 'R' { 'D' } else { ' ' },
                        if entry.worktree == 'R' { 'D' } else { ' ' }
                    ),
                );
            }
        }
        map
    }
}
