//! Pure exact-text replacement planning. No paths, permissions, or filesystem writes.
use relai_exact_replace::find_exact;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_REPLACEMENTS: usize = 50;
const MAX_TEXT_BYTES: usize = 50_000;

fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub fn plan(input: &Value) -> Result<(Value, String), &'static str> {
    let fields = input.as_object().ok_or("Invalid replacement plan.")?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "content" | "expectedSha256" | "replacements"))
    {
        return Err("Invalid replacement plan.");
    }
    let initial = input["content"]
        .as_str()
        .filter(|s| s.len() <= MAX_FILE_BYTES && !s.contains('\0'))
        .ok_or("Preview requires bounded UTF-8 text.")?;
    let expected = input["expectedSha256"]
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or("A lowercase expected SHA-256 is required.")?;
    let original_hash = sha(initial);
    if original_hash != expected {
        return Err("Content changed. Read it again before planning an edit.");
    }
    let replacements = input["replacements"]
        .as_array()
        .filter(|a| (1..=MAX_REPLACEMENTS).contains(&a.len()))
        .ok_or("Provide between 1 and 50 exact replacements.")?;
    let mut next = initial.to_owned();
    let mut results = Vec::with_capacity(replacements.len());
    for op in replacements {
        let obj = op.as_object().ok_or("Invalid replacement.")?;
        if obj
            .keys()
            .any(|key| !matches!(key.as_str(), "oldText" | "newText" | "occurrence"))
        {
            return Err("Invalid replacement.");
        }
        let old = op["oldText"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= MAX_TEXT_BYTES && !s.contains('\0'))
            .ok_or("oldText must be non-empty, bounded UTF-8 text.")?;
        let replacement = op["newText"]
            .as_str()
            .filter(|s| s.len() <= MAX_TEXT_BYTES && !s.contains('\0'))
            .ok_or("newText must be bounded UTF-8 text.")?;
        let occurrence = match obj.get("occurrence") {
            None => None,
            Some(v) => Some(
                v.as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .filter(|v| *v > 0)
                    .ok_or("occurrence must be a positive integer.")?,
            ),
        };
        let selected = occurrence.unwrap_or(1);
        let found = find_exact(old.as_bytes(), next.as_bytes(), selected as u64)
            .map_err(|_| "Invalid replacement.")?;
        let count = found.count;
        if count == 0 {
            return Err("No exact match.");
        }
        if occurrence.is_none() && count != 1 {
            return Err("More than one exact match. Specify occurrence.");
        }
        let span = found
            .selected
            .ok_or("Requested occurrence does not exist.")?;
        let start = usize::try_from(span.start).map_err(|_| "Invalid replacement.")?;
        let end = usize::try_from(span.end).map_err(|_| "Invalid replacement.")?;
        let span = start..end;
        if next.get(span.clone()) != Some(old) {
            return Err("Invalid replacement.");
        }
        if next.len() - old.len() + replacement.len() > MAX_FILE_BYTES {
            return Err("Intermediate replacement exceeds the text size limit.");
        }
        next.replace_range(span, replacement);
        results.push(
            json!({"index":results.len()+1,"matchesBefore":count,"occurrence":selected,
            "oldBytes":old.len(),"newBytes":replacement.len(),"changed":old!=replacement}),
        );
    }
    let changed = initial != next;
    let receipt = json!({"ok":true,"dryRun":true,"operation":"exactReplace","changed":changed,
        "oldSha256":original_hash,"newSha256":sha(&next),"changedFiles":[],"mutationEffect":"none",
        "replacements":results});
    Ok((receipt, next))
}
