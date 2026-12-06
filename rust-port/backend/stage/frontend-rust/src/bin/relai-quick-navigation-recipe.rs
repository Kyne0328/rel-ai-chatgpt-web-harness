// The release catalog supplies pre-normalized labels/search text. Rust computes only
// rank, never route objects, DOM, focus or actions. No runtime IO is needed by Wasm.
const CATALOG: &str = include_str!("catalog.tsv");
const ROWS: usize = 13;
const MAX_QUERY: usize = 48;

fn word_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

fn allowed(b: u8) -> bool {
    word_byte(b) || matches!(b, b' ' | b'.' | b'&' | b'/' | b'-')
}

fn normalized(q: &str) -> bool {
    (2..=MAX_QUERY).contains(&q.len())
        && word_byte(q.as_bytes()[0])
        && word_byte(q.as_bytes()[q.len() - 1])
        && q.bytes().all(allowed)
}

fn fuzzy(pattern: &str, text: &str) -> bool {
    let mut text = text.bytes();
    pattern.bytes().all(|p| text.any(|t| p == t))
}

// 0 = no match; 1..=6 = released stable sort rank 0..=5, shifted by one.
fn score(query: &str, label: &str, search: &str) -> u8 {
    debug_assert!(normalized(query));
    let tokens = || query.split_ascii_whitespace();
    if !tokens().all(|t| search.contains(t) || (t.len() >= 2 && fuzzy(t, search))) {
        return 0;
    }
    if label == query {
        1
    } else if label.contains(query) {
        2
    } else if tokens().all(|t| label.contains(t)) {
        3
    } else if search.contains(query) {
        4
    } else if tokens().all(|t| search.contains(t)) {
        5
    } else {
        6
    }
}

fn row(i: usize) -> Option<[&'static str; 8]> {
    if i >= ROWS {
        return None;
    }
    let mut fields = CATALOG.lines().nth(i)?.split('\t');
    let mut result = [""; 8];
    for field in &mut result {
        *field = fields.next()?;
    }
    (fields.next().is_none()).then_some(result)
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use std::collections::BTreeSet;
    use std::fmt::Write as _;

    let rows: Vec<_> = (0..ROWS)
        .map(|i| row(i).expect("exact release row"))
        .collect();
    assert_eq!(CATALOG.lines().count(), ROWS);
    let mut queries = BTreeSet::new();
    let relevant = [
        "recent tasks",
        "completed tasks",
        "project folders",
        "workspaces",
        "status",
        "troubleshoot",
        "logs",
        "support",
        "preferences",
        "appearance",
        "theme",
        "dark",
        "light",
        "app updates",
        "connection",
        "privacy",
        "data",
        "analytics",
        "usage",
        "settings",
        "running commands",
        "browser",
        "chatgpt tools",
        "extensions",
        "activity",
        "overview",
        "about",
        "project",
        "tasks",
        "application",
        "rel.ai",
        "mcp",
    ];
    for phrase in rows
        .iter()
        .map(|fields| fields[7].strip_prefix("settings · ").unwrap_or(fields[7]))
        .chain(relevant)
    {
        assert!(phrase.is_ascii());
        for len in 2..=phrase.len().min(MAX_QUERY) {
            let prefix = &phrase[..len];
            if normalized(prefix) {
                queries.insert(prefix);
            }
        }
    }
    assert!((100..=400).contains(&queries.len()));

    fn quoted(text: &str) -> String {
        let mut value = String::from("\"");
        for c in text.chars() {
            match c {
                '"' | '\\' => {
                    value.push('\\');
                    value.push(c);
                }
                c if c.is_control() => {
                    write!(value, "\\u{:04x}", c as u32).unwrap();
                }
                c => value.push(c),
            }
        }
        value.push('"');
        value
    }

    println!("{{\"schemaVersion\":1,\"catalog\":[");
    for (i, fields) in rows.iter().enumerate() {
        let descriptor = fields[..7].iter().map(|s| quoted(s)).collect::<Vec<_>>();
        println!(
            "[{}]{}",
            descriptor.join(","),
            if i + 1 == ROWS { "" } else { "," }
        );
    }
    println!("],\"ranks\":{{");
    for (i, query) in queries.iter().enumerate() {
        let vector: String = rows
            .iter()
            .map(|r| char::from(b'0' + score(query, r[7], r[6])))
            .collect();
        println!(
            "{}:\"{vector}\"{}",
            quoted(query),
            if i + 1 == queries.len() { "" } else { "," }
        );
    }
    println!("}}}}");
}

// This ABI is only used by the detached offline oracle, not imported in the UI.
#[cfg(target_arch = "wasm32")]
mod offline_oracle {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};
    const INVALID: u8 = u8::MAX;
    static INPUT: [AtomicU8; MAX_QUERY] = [const { AtomicU8::new(0) }; MAX_QUERY];

    #[unsafe(no_mangle)]
    pub extern "C" fn query_byte(index: u32, byte: u32) -> u32 {
        let Some(slot) = INPUT.get(index as usize) else {
            return 0;
        };
        let Ok(byte) = u8::try_from(byte) else {
            return 0;
        };
        if !allowed(byte) {
            return 0;
        }
        slot.store(byte, Ordering::Relaxed);
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn rank_code(index: u32, len: u32) -> u32 {
        let len = len as usize;
        let mut input = [0; MAX_QUERY];
        let Some(window) = input.get_mut(..len) else {
            return u32::from(INVALID);
        };
        for (out, byte) in window.iter_mut().zip(&INPUT) {
            *out = byte.load(Ordering::Relaxed);
        }
        let Ok(q) = std::str::from_utf8(window) else {
            return u32::from(INVALID);
        };
        let Some(fields) = row(index as usize) else {
            return u32::from(INVALID);
        };
        if !normalized(q) {
            return u32::from(INVALID);
        }
        u32::from(score(q, fields[7], fields[6]))
    }
}
