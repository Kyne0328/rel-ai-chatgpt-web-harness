//! Digest verification and result construction for an already-admitted saved review.
//! A stored checksum is not an issuance pin, a grant, or proof of workspace ownership.
//! Callers independently select the record, verify its provenance/workspace as required,
//! and supply the exact UTF-8 JSON.stringify(payload) bytes (not a sorted reserialization).
#![forbid(unsafe_code)]

use serde::de::{Error as _, MapAccess, Visitor};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt};
use subtle::ConstantTimeEq;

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
        || !requested_id.strip_prefix("review_").is_some_and(|s| {
            (24..=160).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return Err(ReplayError::InvalidInput);
    }
    let actual = format!("{:x}", Sha256::digest(payload_json));
    if !bool::from(actual.as_bytes().ct_eq(expected_sha256.as_bytes())) {
        return Err(ReplayError::IntegrityMismatch);
    }
    let quote = |s: &str| serde_json::to_string(s).map_err(|_| ReplayError::InvalidInput);
    let (id, digest, date) = (
        quote(requested_id)?,
        quote(expected_sha256)?,
        quote(created_at)?,
    );
    let mut input = serde_json::Deserializer::from_slice(payload_json);
    let output = serde::de::Deserializer::deserialize_map(
        &mut input,
        Projection {
            metadata: [&id, &digest, &date, "true"],
            output: String::with_capacity(payload_json.len() + 256),
        },
    )
    .map_err(|_| ReplayError::InvalidInput)?;
    input.end().map_err(|_| ReplayError::InvalidInput)?;
    if output.len() > MAX_RECEIPT_BYTES {
        return Err(ReplayError::InvalidInput);
    }
    Ok(output.into_bytes())
}
