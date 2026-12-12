//! Digest verification and result construction for an already-admitted saved review.
//! A stored checksum is not an issuance pin, a grant, or proof of workspace ownership.
//! Callers independently select the record, verify its provenance/workspace as required,
//! and supply the exact UTF-8 JSON.stringify(payload) bytes (not a sorted reserialization).
#![forbid(unsafe_code)]

use serde::de::{Error as _, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::{collections::HashSet, fmt};

mod checksum;
pub use checksum::ReplayChecksum;

pub const MAX_PAYLOAD_BYTES: usize = 128 * 1024;
pub const MAX_CREATED_AT_BYTES: usize = 64;
pub const MAX_RECEIPT_BYTES: usize = MAX_PAYLOAD_BYTES + 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum ReplayError {
    InvalidInput,
    IntegrityMismatch,
}

const KEYS: [&str; 4] = [
    r#""checkpointId""#,
    r#""payloadSha256""#,
    r#""createdAt""#,
    r#""replayed""#,
];

struct Projection<'a> {
    metadata: [&'a str; 4],
    output: String,
}

fn put_field(output: &mut String, key: &str, value: &str) {
    if output.len() > 1 {
        output.push(',');
    }
    output.push_str(key);
    output.push(':');
    output.push_str(value);
}

impl<'de> Visitor<'de> for Projection<'_> {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a compact saved review object")
    }

    // The durable v1 validator also accepted arrays. Only the installed
    // record reader opts into their object-spread projection.
    fn visit_seq<S: serde::de::SeqAccess<'de>>(
        mut self,
        mut elements: S,
    ) -> Result<String, S::Error> {
        self.output.push('{');
        let mut index = 0usize;
        while let Some(value) = elements.next_element::<&'de RawValue>()? {
            put_field(&mut self.output, &format!("\"{index}\""), value.get());
            index += 1;
        }
        for (key, value) in KEYS.into_iter().zip(self.metadata) {
            put_field(&mut self.output, key, value);
        }
        self.output.push('}');
        Ok(self.output)
    }

    fn visit_map<M: MapAccess<'de>>(mut self, mut fields: M) -> Result<String, M::Error> {
        self.output.push('{');
        let mut present = [false; 4];
        let mut seen = HashSet::new();
        while let Some((key, value)) = fields.next_entry::<&'de RawValue, &'de RawValue>()? {
            let key = key.get();
            // Keys arrive in JSON.stringify order. Keep even escaped UTF-16
            // code units intact; never round-trip nested data through a Rust map.
            if !seen.insert(key) {
                return Err(M::Error::custom("duplicate payload key"));
            }
            // Escaped aliases of these ASCII names cannot come from JSON.stringify.
            if key.contains('\\')
                && serde_json::from_str::<String>(key)
                    .ok()
                    .is_some_and(|s| KEYS.iter().any(|raw| raw[1..raw.len() - 1] == s))
            {
                return Err(M::Error::custom("noncanonical replay metadata key"));
            }
            let value = if let Some(index) = KEYS.iter().position(|&s| s == key) {
                present[index] = true;
                self.metadata[index]
            } else {
                value.get()
            };
            put_field(&mut self.output, key, value);
        }
        // Object spread overwrites existing metadata in place; only missing keys append.
        for (i, key) in KEYS.iter().enumerate() {
            if !present[i] {
                put_field(&mut self.output, key, self.metadata[i]);
            }
        }
        self.output.push('}');
        Ok(self.output)
    }
}

/// Return compact JSON for the same raw replay result as v1.3.0 (before public
/// connector redaction). In particular, the ID is the admitted request's ID and
/// the workspace alias, omitted legacy fields, and diff come from the *saved* payload.
/// This function accepts only the bounded object-shaped slice, not arbitrary state files.
pub fn verify_and_project(
    payload_json: &[u8],
    expected_sha256: &str,
    requested_id: &str,
    created_at: &str,
) -> Result<Vec<u8>, ReplayError> {
    if payload_json.is_empty()
        || payload_json.len() > MAX_PAYLOAD_BYTES
        || created_at.len() > MAX_CREATED_AT_BYTES
        || expected_sha256.len() != 64
        || !expected_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !valid_checkpoint_id(requested_id)
    {
        return Err(ReplayError::InvalidInput);
    }
    let mut checksum = ReplayChecksum::default();
    checksum.update(payload_json);
    if !checksum.matches(expected_sha256.as_bytes()) {
        return Err(ReplayError::IntegrityMismatch);
    }
    let quote = |s: &str| serde_json::to_string(s).map_err(|_| ReplayError::InvalidInput);
    let (id, digest, date) = (
        quote(requested_id)?,
        quote(expected_sha256)?,
        quote(created_at)?,
    );
    let output = project(payload_json, [&id, &digest, &date, "true"], false)?;
    if output.len() > MAX_RECEIPT_BYTES {
        return Err(ReplayError::InvalidInput);
    }
    Ok(output.into_bytes())
}

// The old finite helper accepts 128 KiB; the public checkpoint issuer can
// persist a 5 MiB review plus escaping, headers and status. Keep its complete
// record inside the installed transport budget even after JSON quoting.
pub const MAX_RECORD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum RecordError {
    Invalid,
    WrongWorkspace,
    IntegrityMismatch,
}

pub fn valid_checkpoint_id(id: &str) -> bool {
    id.strip_prefix("review_").is_some_and(|s| {
        (24..=160).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

// The stock writer persists JSON.stringify(record, null, 2), but hashes
// JSON.stringify(record.payload). The parsed RawValue is already valid JSON.
// Remove only its formatting bytes, never whitespace inside a quoted string.
// Do not reorder numeric keys or round-trip numbers, escapes or UTF-16 units.
fn issuer_bytes(payload: &RawValue) -> Vec<u8> {
    let mut compact = Vec::with_capacity(payload.get().len());
    let (mut quoted, mut escaped) = (false, false);
    for b in payload.get().bytes() {
        if !quoted && b.is_ascii_whitespace() {
            continue;
        }
        compact.push(b);
        if escaped {
            escaped = false;
        } else if quoted && b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            quoted = !quoted;
        }
    }
    compact
}

/// Project one authenticated, descriptor-pinned v1 review. Callers derive
/// the workspace key from the authorized *physical* workspace. The record's
/// historical display alias and id are not used to select that workspace.
pub fn project_saved_record(
    record: &[u8],
    workspace_key: &str,
    requested_id: &str,
) -> Result<String, RecordError> {
    use RecordError::{IntegrityMismatch, Invalid, WrongWorkspace};
    use std::collections::BTreeMap;
    if record.len() > MAX_RECORD_BYTES || !valid_checkpoint_id(requested_id) {
        return Err(Invalid);
    }
    let fields: BTreeMap<String, &RawValue> =
        serde_json::from_slice(record).map_err(|_| Invalid)?;
    let field = |k: &str| fields.get(k).copied().ok_or(Invalid);
    let text = |k: &str| serde_json::from_str::<String>(field(k)?.get()).map_err(|_| Invalid);
    let digest = text("payloadSha256")?;
    let created = field("createdAt")?.get();
    let payload = field("payload")?;
    let saved_key = text("workspaceKey")?;
    let hex = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if serde_json::from_str::<f64>(field("schemaVersion")?.get()).ok() != Some(1.0)
        || !valid_checkpoint_id(&text("checkpointId")?)
        || saved_key.len() != 32
        || !hex(&saved_key)
        || digest.len() != 64
        || !hex(&digest)
        || !created.starts_with('"')
        || !payload.get().starts_with(['{', '['])
    {
        return Err(Invalid);
    }
    if saved_key != workspace_key {
        return Err(WrongWorkspace);
    }
    let compact = issuer_bytes(payload);
    let mut checksum = ReplayChecksum::default();
    checksum.update(&compact);
    if !checksum.matches(digest.as_bytes()) {
        return Err(IntegrityMismatch);
    }
    // These two fields are narrow ASCII by construction. createdAt remains
    // an admitted raw JSON string, including the original UTF-16 escapes.
    let id = format!("\"{requested_id}\"");
    let sha = format!("\"{digest}\"");
    project(&compact, [&id, &sha, created, "true"], true).map_err(|_| Invalid)
}

fn project(
    payload_json: &[u8],
    metadata: [&str; 4],
    allow_array: bool,
) -> Result<String, ReplayError> {
    let mut input = serde_json::Deserializer::from_slice(payload_json);
    let projection = Projection {
        metadata,
        output: String::with_capacity(payload_json.len() + 256),
    };
    let output = if allow_array && payload_json.first() == Some(&b'[') {
        serde::de::Deserializer::deserialize_seq(&mut input, projection)
    } else {
        serde::de::Deserializer::deserialize_map(&mut input, projection)
    }
    .map_err(|_| ReplayError::InvalidInput)?;
    input.end().map_err(|_| ReplayError::InvalidInput)?;
    Ok(output)
}
