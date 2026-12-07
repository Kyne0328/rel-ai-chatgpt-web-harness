//! Bounded data verifier for one already-closed, owner-pinned v1.3.0 review.
//! Stock d3fe775b8f61d858c6e205fba970bc4a21f43376: reviewCheckpoints.js,
//! durableState.ts, bridge/review.js, repo/gitStatus.ts and tools/callTool.js.
//! No paths, file access, commands, mutation, or checkpoint creation here.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ops::Range;

pub(crate) const MAX_REVIEW_CHECKPOINT_BYTES: usize = 128 * 1024;
const MAX_DIFF: usize = 16 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_VALUES: usize = 256;

pub(crate) struct ReviewReplayPin<'a> {
    pub(crate) checkpoint_id: &'a str,
    pub(crate) workspace_alias: &'a str,
    pub(crate) workspace_key: &'a str,
    pub(crate) raw_sha256: [u8; 32],
    pub(crate) payload_sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvalidReviewCheckpoint;

type Checked<T> = Result<T, InvalidReviewCheckpoint>;

fn require(ok: bool) -> Checked<()> {
    if ok { Ok(()) } else { Err(InvalidReviewCheckpoint) }
}

const RECORD_FIELDS: &[&str] = &[
    "schemaVersion", "checkpointId", "workspaceKey", "workspace", "createdAt", "payloadSha256",
    "payload",
];

const PAYLOAD_FIELDS: &[&str] = &[
    "ok", "workspace", "staged", "redactSensitive", "reviewScope", "reviewedScope", "reviewHash",
    "reviewedFiles", "excludedWorkspaceFilesComplete", "excludedWorkspaceFiles", "path", "status",
    "branch", "aheadBehind", "statusEntries", "sessionChangedFiles", "baselineChangedFiles",
    "untrackedSessionFiles", "untrackedBaselineFiles", "diff", "diffTruncated", "untrackedReadOmitted",
    "sensitiveReview", "sensitiveValuesReturned", "exitCode",
];

const ENTRY_FIELDS: &[&str] = &["path", "indexStatus", "worktreeStatus", "untracked", "raw", "owner"];

/// Hash the actual stock property order and lexical representation, not a
/// serde map serialization. A second output checks the exact stock writer's
/// two-space layout and final LF. The cursor only removes formatting spacing
/// from tokens; it never unescapes or rewrites the digest input.
struct StockJson<'a> {
    raw: &'a [u8],
    position: usize,
    visits: usize,
    compact: Vec<u8>,
    pretty: Vec<u8>,
    payload: Option<Range<usize>>,
}

impl<'a> StockJson<'a> {
    fn new(raw: &'a [u8]) -> Self {
        Self {
            raw,
            position: 0,
            visits: 0,
            compact: Vec::with_capacity(raw.len()),
            pretty: Vec::with_capacity(raw.len()),
            payload: None,
        }
    }

    fn skip(&mut self) {
        while matches!(self.raw.get(self.position), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.position += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.raw.get(self.position).copied()
    }

    fn consume(&mut self, byte: u8) -> Checked<()> {
        require(self.peek() == Some(byte))?;
        self.position += 1;
        self.compact.push(byte);
        self.pretty.push(byte);
        Ok(())
    }

    fn indent(&mut self, depth: usize) {
        self.pretty.push(b'\n');
        for _ in 0..depth * 2 {
            self.pretty.push(b' ');
        }
    }

    fn emit(&mut self, start: usize) {
        let token = &self.raw[start..self.position];
        self.compact.extend_from_slice(token);
        self.pretty.extend_from_slice(token);
    }

    fn string(&mut self) -> Checked<String> {
        require(self.peek() == Some(b'"'))?;
        let start = self.position;
        self.position += 1;
        loop {
            let byte = self.raw.get(self.position).copied().ok_or(InvalidReviewCheckpoint)?;
            self.position += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    require(self.position < self.raw.len())?;
                    self.position += 1;
                }
                0..=31 => return Err(InvalidReviewCheckpoint),
                _ => {}
            }
        }
        let token = &self.raw[start..self.position];
        let decoded: String = serde_json::from_slice(token).map_err(|_| InvalidReviewCheckpoint)?;
        // For valid UTF-8 scalar strings the two encoders use the same JSON
        // escapes. Exclude nonstock escape synonyms and lone surrogates.
        let stock_lexeme = serde_json::to_string(&decoded).map_err(|_| InvalidReviewCheckpoint)?;
        require(stock_lexeme.as_bytes() == token)?;
        self.emit(start);
        Ok(decoded)
    }

    fn value(&mut self, depth: usize) -> Checked<()> {
        self.visits += 1;
        require(self.visits <= MAX_VALUES && depth <= MAX_DEPTH)?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(|_| ()),
            Some(_) => {
                let start = self.position;
                while let Some(b'a'..=b'z' | b'0'..=b'9') = self.raw.get(self.position) {
                    self.position += 1;
                }
                // This exact selected receipt needs only schema version 1,
                // exit code 0, booleans and null. No alternative numeric lexemes.
                require(matches!(&self.raw[start..self.position], b"0" | b"1" | b"true" | b"false" | b"null"))?;
                self.emit(start);
                Ok(())
            }
            None => Err(InvalidReviewCheckpoint),
        }
    }

    fn object(&mut self, depth: usize) -> Checked<()> {
        self.consume(b'{')?;
        let expected_order = match depth {
            0 => Some(RECORD_FIELDS),
            1 => Some(PAYLOAD_FIELDS),
            3 => Some(ENTRY_FIELDS),
            _ => None,
        };
        let mut seen = HashSet::new();
        let mut count = 0;
        if self.peek() != Some(b'}') {
            loop {
                self.indent(depth + 1);
                let key = self.string()?;
                require(seen.insert(key.clone()))?;
                if let Some(fields) = expected_order {
                    require(fields.get(count).copied() == Some(key.as_str()))?;
                }
                count += 1;
                self.consume(b':')?;
                self.pretty.push(b' ');
                let start = self.compact.len();
                self.value(depth + 1)?;
                if depth == 0 && key == "payload" {
                    self.payload = Some(start..self.compact.len());
                }
                if self.peek() != Some(b',') {
                    break;
                }
                self.consume(b',')?;
            }
            self.indent(depth);
        }
        if let Some(fields) = expected_order {
            require(count == fields.len())?;
        }
        self.consume(b'}')
    }

    fn array(&mut self, depth: usize) -> Checked<()> {
        self.consume(b'[')?;
        if self.peek() != Some(b']') {
            loop {
                self.indent(depth + 1);
                self.value(depth + 1)?;
                if self.peek() != Some(b',') {
                    break;
                }
                self.consume(b',')?;
            }
            self.indent(depth);
        }
        self.consume(b']')
    }

    fn parse(mut self) -> Checked<(Value, Vec<u8>)> {
        require(self.peek() == Some(b'{'))?;
        self.value(0)?;
        self.pretty.push(b'\n');
        require(self.pretty.as_slice() == self.raw)?;
        let payload = self.compact[self.payload.ok_or(InvalidReviewCheckpoint)?].to_vec();
        let value = serde_json::from_slice(&self.compact).map_err(|_| InvalidReviewCheckpoint)?;
        Ok((value, payload))
    }
}

fn digest_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |any, (&a, &b)| any | (a ^ b)) == 0
}

fn digest_hex(digest: &[u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for &byte in digest {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    text
}

fn hex_lower(value: &str, size: usize) -> bool {
    value.len() == size && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn name(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn plain_path(value: &str) -> bool {
    let Some((stem, suffix)) = value.rsplit_once('.') else { return false };
    name(stem, 62)
        && matches!(suffix, "md" | "txt")
        && !matches!(stem.to_ascii_lowercase().as_str(),
            "secret" | "secrets" | "credential" | "credentials" | "password" | "passwords" |
            "token" | "tokens" | "con" | "prn" | "aux" | "nul")
}

fn plausible_created_at(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 24 {
        return false;
    }
    for (i, c) in b.iter().copied().enumerate() {
        let ok = match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'.',
            23 => c == b'Z',
            _ => c.is_ascii_digit(),
        };
        if !ok {
            return false;
        }
    }
    let digits = |r: Range<usize>| b[r].iter().fold(0u16, |n, &d| n * 10 + (d - b'0') as u16);
    let year = digits(0..4);
    let month = digits(5..7);
    let day = digits(8..10);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    year >= 1970 && (1..=max_day).contains(&day)
        && digits(11..13) <= 23 && digits(14..16) <= 59 && digits(17..19) <= 59
}

fn string_field<'a>(m: &'a Map<String, Value>, field: &str) -> Checked<&'a str> {
    m.get(field).and_then(Value::as_str).ok_or(InvalidReviewCheckpoint)
}

fn check_text_diff(diff: &str, path: &str) -> Checked<()> {
    // A released review may preserve process output without a terminal LF.
    // Validate the last hunk line normally; hash and return the original bytes.
    require(!diff.is_empty() && diff.len() <= MAX_DIFF)?;
    require(!diff.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\n'))
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' |
                '\u{2066}'..='\u{2069}' | '\u{feff}')
    }))?;
    let sensitive = diff.to_ascii_lowercase();
    for marker in [
        "-----begin private key-----", "-----begin rsa private key-----",
        "-----begin ec private key-----", "-----begin openssh private key-----",
        "-----begin encrypted private key-----", "authorization: bearer ",
    ] {
        require(!sensitive.contains(marker))?;
    }
    let mut lines = diff.lines();
    require(lines.next() == Some(format!("diff --git a/{path} b/{path}").as_str()))?;
    let index = lines.next().and_then(|l| l.strip_prefix("index ")).ok_or(InvalidReviewCheckpoint)?;
    let (ids, mode) = index.split_once(' ').ok_or(InvalidReviewCheckpoint)?;
    let (left, right) = ids.split_once("..").ok_or(InvalidReviewCheckpoint)?;
    require(matches!(mode, "100644" | "100755")
        && (7..=40).contains(&left.len()) && (7..=40).contains(&right.len())
        && hex_lower(left, left.len()) && hex_lower(right, right.len())
        && left != right)?;
    require(lines.next() == Some(format!("--- a/{path}").as_str()))?;
    require(lines.next() == Some(format!("+++ b/{path}").as_str()))?;
    let mut hunk = None;
    let mut changed = false;
    for line in lines {
        if let Some(ranges) = line.strip_prefix("@@ -").and_then(|header| header.split_once(" @@")) {
            require(hunk.map_or(true, |n| n == (0, 0)) && ranges.0.len() <= 32)?;
            let (old, new) = ranges.0.split_once(" +").ok_or(InvalidReviewCheckpoint)?;
            let length = |r: &str| -> Checked<u16> {
                let number = |n: &str| -> Checked<u16> {
                    require(!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?;
                    n.parse().map_err(|_| InvalidReviewCheckpoint)
                };
                if let Some((start, count)) = r.split_once(',') {
                    number(start)?;
                    number(count)
                } else {
                    number(r)?;
                    Ok(1)
                }
            };
            hunk = Some((length(old)?, length(new)?));
        } else {
            let (old, new) = hunk.as_mut().ok_or(InvalidReviewCheckpoint)?;
            let prefix = line.as_bytes().first().copied().ok_or(InvalidReviewCheckpoint)?;
            let subtract = |n: &mut u16| -> Checked<()> {
                *n = n.checked_sub(1).ok_or(InvalidReviewCheckpoint)?;
                Ok(())
            };
            match prefix {
                b'-' => { subtract(old)?; changed = true; }
                b'+' => { subtract(new)?; changed = true; }
                b' ' => { subtract(old)?; subtract(new)?; }
                _ => return Err(InvalidReviewCheckpoint),
            }
        }
    }
    require(hunk == Some((0, 0)) && changed)
}

fn validate_payload(payload: &Map<String, Value>, alias: &str) -> Checked<()> {
    for (key, expected) in [
        ("ok", true), ("redactSensitive", false), ("excludedWorkspaceFilesComplete", true),
        ("diffTruncated", false), ("untrackedReadOmitted", false), ("sensitiveValuesReturned", false),
    ] {
        require(payload.get(key).and_then(Value::as_bool) == Some(expected))?;
    }
    require(payload.get("exitCode").and_then(Value::as_u64) == Some(0)
        && payload.get("aheadBehind") == Some(&Value::Null)
        && string_field(payload, "workspace")? == alias
        && string_field(payload, "reviewScope")? == "workspace"
        && string_field(payload, "reviewedScope")? == "workspace")?;
    for key in [
        "excludedWorkspaceFiles", "sessionChangedFiles", "baselineChangedFiles",
        "untrackedSessionFiles", "untrackedBaselineFiles", "sensitiveReview",
    ] {
        require(payload.get(key).and_then(Value::as_array).is_some_and(Vec::is_empty))?;
    }
    let staged = payload.get("staged").and_then(Value::as_bool).ok_or(InvalidReviewCheckpoint)?;
    let path = string_field(payload, "path")?;
    let branch = string_field(payload, "branch")?;
    require(plain_path(path) && name(branch, 80))?;
    let entries = payload.get("statusEntries").and_then(Value::as_array).ok_or(InvalidReviewCheckpoint)?;
    let files = payload.get("reviewedFiles").and_then(Value::as_array).ok_or(InvalidReviewCheckpoint)?;
    let status = string_field(payload, "status")?;
    let diff = string_field(payload, "diff")?;
    check_text_diff(diff, path)?;
    require(files.len() == 1 && files[0].as_str() == Some(path) && entries.len() == 1)?;
    let entry = entries[0].as_object().ok_or(InvalidReviewCheckpoint)?;
    let (index, worktree) = if staged { ("M", " ") } else { (" ", "M") };
    let status_line = format!("{index}{worktree} {path}");
    require(entry.len() == 6
        && string_field(entry, "path")? == path
        && string_field(entry, "owner")? == "unknown"
        && string_field(entry, "indexStatus")? == index
        && string_field(entry, "worktreeStatus")? == worktree
        && string_field(entry, "raw")? == status_line
        && entry.get("untracked").and_then(Value::as_bool) == Some(false)
        && status == format!("## {branch}\n{status_line}\n"))?;
    let mut review_hash = Sha256::new();
    review_hash.update(diff.as_bytes());
    review_hash.update(b"[]");
    require(string_field(payload, "reviewHash")? == format!("{:x}", review_hash.finalize()))
}

/// The caller, not this pure verifier, authenticates provenance of the closed
/// stock artifact: two digests detect substitution, not who issued the pin.
pub(crate) fn verify_review_checkpoint(raw: &[u8], pin: &ReviewReplayPin<'_>) -> Checked<Value> {
    require(!raw.is_empty() && raw.len() <= MAX_REVIEW_CHECKPOINT_BYTES)?;
    let suffix = pin.checkpoint_id.strip_prefix("review_").ok_or(InvalidReviewCheckpoint)?;
    require(suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && name(pin.workspace_alias, 64) && hex_lower(pin.workspace_key, 32))?;
    require(digest_eq(&Sha256::digest(raw).into(), &pin.raw_sha256))?;
    let (record, payload_bytes) = StockJson::new(raw).parse()?;
    let mut record = match record { Value::Object(m) => m, _ => return Err(InvalidReviewCheckpoint) };
    let checkpoint_id = string_field(&record, "checkpointId")?.to_owned();
    let created_at = string_field(&record, "createdAt")?.to_owned();
    let digest = string_field(&record, "payloadSha256")?.to_owned();
    require(record.get("schemaVersion").and_then(Value::as_u64) == Some(1)
        && checkpoint_id == pin.checkpoint_id
        && string_field(&record, "workspace")? == pin.workspace_alias
        && string_field(&record, "workspaceKey")? == pin.workspace_key
        && plausible_created_at(&created_at)
        && digest == digest_hex(&pin.payload_sha256))?;
    let payload = match record.remove("payload") {
        Some(Value::Object(m)) => m,
        _ => return Err(InvalidReviewCheckpoint),
    };
    validate_payload(&payload, pin.workspace_alias)?;
    require(["checkpointId", "payloadSha256", "createdAt", "replayed"]
        .iter().all(|name| !payload.contains_key(*name)))?;
    // The staged caller still supplies both independent digests; the
    // canonical producer only verifies and projects the exact compact bytes.
    let projected =
        relai_review_replay::verify_and_project(&payload_bytes, &digest, &checkpoint_id, &created_at)
            .map_err(|_| InvalidReviewCheckpoint)?;
    serde_json::from_slice(&projected).map_err(|_| InvalidReviewCheckpoint)
}

#[cfg(test)]
#[path = "released_owned_review_replay_tests.rs"]
mod tests;
