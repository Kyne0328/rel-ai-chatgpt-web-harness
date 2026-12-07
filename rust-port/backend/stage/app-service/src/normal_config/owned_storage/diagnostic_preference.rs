//! Exact local diagnostic consent preference. No export destination or
//! delivery data leaves the already owned config. Other bytes and backups
//! are not rewritten, including fields a newer/older consumer may recognize.
use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiagnosticPreference {
    pub enabled: bool,
    pub endpoint_configured: bool,
    pub sample_ratio: f64,
}

// These offsets are computed only after serde has validated the entire
// bounded document. Scan strings (including escaped names) and structural
// boundaries, but never reserialize unrelated keys or their values.
const TELEMETRY: &str = "telemetry";
const ENABLED: &str = "diagnosticsEnabled";
fn whitespace(raw: &[u8], i: &mut usize) {
    while matches!(raw.get(*i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        *i += 1;
    }
}
fn string_end(raw: &[u8], mut i: usize) -> Option<usize> {
    if raw.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while let Some(byte) = raw.get(i) {
        i += 1;
        match byte {
            b'"' => return Some(i),
            b'\\' => i += 1,
            _ => {}
        }
    }
    None
}
fn value_end(raw: &[u8], mut i: usize) -> Option<usize> {
    let mut nested = 0usize;
    while let Some(byte) = raw.get(i) {
        match byte {
            b'"' => {
                i = string_end(raw, i)?;
                continue;
            }
            b'{' | b'[' => nested += 1,
            b'}' | b']' if nested > 0 => nested -= 1,
            b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t' if nested == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}
// Outer None rejects an unproved shape (including duplicate target keys).
// A proved absent field is Some(None), distinct from that rejection.
fn object_field(raw: &[u8], mut i: usize, key: &str) -> Option<Option<Range<usize>>> {
    whitespace(raw, &mut i);
    if raw.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut found = None;
    loop {
        whitespace(raw, &mut i);
        if raw.get(i) == Some(&b'}') {
            return Some(found);
        }
        let end = string_end(raw, i)?;
        let field = serde_json::from_slice::<String>(&raw[i..end]).ok()?;
        i = end;
        whitespace(raw, &mut i);
        if raw.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        whitespace(raw, &mut i);
        let end = value_end(raw, i)?;
        if i == end {
            return None;
        }
        if field == key && found.replace(i..end).is_some() {
            return None;
        }
        i = end;
        whitespace(raw, &mut i);
        match raw.get(i) {
            Some(b',') => i += 1,
            Some(b'}') => return Some(found),
            _ => return None,
        }
    }
}

fn edit(raw: &[u8]) -> Option<Range<usize>> {
    let section = object_field(raw, 0, TELEMETRY)??;
    let span = object_field(raw, section.start, ENABLED)??;
    matches!(&raw[span.clone()], b"true" | b"false").then_some(span)
}

/// Only display the value already produced by the release normalizer. An owned
/// old config's supported fallback need not be editable, but ambiguous fields
/// still cannot supply a displayed consent preference.
fn readable(raw: &[u8]) -> Option<()> {
    let Some(section) = object_field(raw, 0, TELEMETRY)? else {
        return Some(());
    };
    if raw.get(section.start) == Some(&b'{')
        && object_field(raw, section.start, ENABLED)?.is_none()
    {
        // In the absence of the new key, this is the only legacy fallback.
        object_field(raw, section.start, "enabled")?;
    }
    Some(())
}

impl OwnedDefaultStorage {
    fn diagnostic_config_current(&self) -> io::Result<Directory> {
        let dir = self.location.directory(false)?;
        if id(&dir.0)? != self.identity
            || id(&self.state)? != self.identity
            || dir.0.metadata()?.mode() & 0o7777 != 0o700
        {
            return Err(reject());
        }
        Ok(dir)
    }

    fn diagnostic_snapshot(
        &self,
        dir: &Directory,
        name: &CStr,
    ) -> io::Result<(Snapshot, DiagnosticPreference)> {
        let Slot::Valid(snapshot, doc) = dir.read(name)? else {
            return Err(reject());
        };
        if doc["version"].as_u64() != Some(7) || snapshot.metadata().mode() & 0o7777 != 0o600 {
            return Err(reject());
        }
        let normalized = self.location.normalize(&doc)?;
        check_layout(self.location.home(), &normalized)?;
        let telemetry = &normalized[TELEMETRY];
        let preference = DiagnosticPreference {
            enabled: telemetry[ENABLED].as_bool().ok_or_else(reject)?,
            endpoint_configured: telemetry["endpoint"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            sample_ratio: telemetry["sampleRatio"].as_f64().ok_or_else(reject)?,
        };
        dir.check(name, &snapshot)?;
        self.diagnostic_config_current()?;
        Ok((snapshot, preference))
    }

    pub fn diagnostic_preference(&self) -> io::Result<DiagnosticPreference> {
        let dir = self.diagnostic_config_current()?;
        let (snapshot, preference) = self.diagnostic_snapshot(&dir, &self.location.name()?)?;
        readable(snapshot.bytes()).ok_or_else(reject)?;
        Ok(preference)
    }

    /// No path, extra settings, raw bytes, or alternate destination may be
    /// supplied by the caller. The session gate is independent of config CAS.
    pub fn save_diagnostic_preference(
        &self,
        enabled: bool,
        still_owned: impl Fn() -> io::Result<()>,
        published: impl FnOnce(),
    ) -> io::Result<DiagnosticPreference> {
        still_owned()?;
        let dir = self.diagnostic_config_current()?;
        let _lock = Lock::take(&dir)?;
        let name = self.location.name()?;
        let (original, existing) = self.diagnostic_snapshot(&dir, &name)?;
        let editor = edit(original.bytes()).ok_or_else(reject)?;
        let locked = || {
            self.diagnostic_config_current()?;
            dir.check(&name, &original)?;
            still_owned()
        };
        if existing.enabled == enabled {
            // A positive acknowledgement does not create a config or backup
            // when the user's intended preference was already effective.
            locked()?;
            return Ok(existing);
        }
        let chosen: &[u8] = if enabled { b"true" } else { b"false" };
        let payload = [
            &original.bytes()[..editor.start],
            chosen,
            &original.bytes()[editor.end..],
        ]
        .concat();
        if payload.len() as u64 > CONFIG_LIMIT {
            return Err(reject());
        }
        dir.publish_checked_observing(&name, &payload, true, locked, published)?;
        let (saved, preference) = self.diagnostic_snapshot(&dir, &name)?;
        if saved.bytes() != payload || preference.enabled != enabled {
            return Err(reject());
        }
        still_owned()?;
        Ok(preference)
    }
}
