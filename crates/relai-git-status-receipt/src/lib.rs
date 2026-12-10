//! Repository status receipt over an owner's observed facts. No Git parser,
//! executable, credential, root, path admission, or mutation belongs here.

const MIN_BYTES: f64 = 1000.0;
const MAX_BYTES: f64 = 5.0 * 1024.0 * 1024.0;
const DEFAULT_BYTES: f64 = 1024.0 * 1024.0;
const HEAD: u32 = 1;
const BASELINE: u32 = 2;
const FAILURE: u32 = 4;
const SCOPED: u32 = 8;
const OK: u32 = 1 << 16;
const TASK_SUMMARY: u32 = 1 << 17;

pub const FIELDS: [&str; 16] = [
    "ok",
    "workspace",
    "branch",
    "aheadBehind",
    "unborn",
    "repositoryHead",
    "status",
    "statusEntries",
    "changedFiles",
    "untrackedFiles",
    "sessionChangedFiles",
    "baselineChangedFiles",
    "untrackedSessionFiles",
    "untrackedBaselineFiles",
    "baselineSource",
    "stderr",
];

pub fn receipt_fields(facts: u32) -> Option<u32> {
    if facts & !(HEAD | BASELINE | FAILURE | SCOPED) != 0 {
        return None;
    }
    let mut layout = u16::MAX as u32;
    if facts & HEAD == 0 {
        layout &= !(1 << 5);
    }
    if facts & BASELINE == 0 {
        layout &= !(1 << 14);
    }
    if facts & FAILURE == 0 {
        layout &= !(1 << 15);
        layout |= OK;
    }
    if facts & SCOPED != 0 {
        layout |= TASK_SUMMARY;
    }
    Some(layout)
}

pub fn byte_budget(raw: f64) -> f64 {
    if raw.is_finite() {
        raw.clamp(MIN_BYTES, MAX_BYTES)
    } else {
        DEFAULT_BYTES
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Segment {
    Whole(u32),
    Clip(u32),
}

/// Each observed branch/status line contributes a suffix newline, even when
/// its text fills the remaining budget; diagnostics have no suffix.
pub fn segment(used: u32, encoded: u32, cap: f64, line: bool) -> Option<Segment> {
    if !cap.is_finite() || !(MIN_BYTES..=MAX_BYTES).contains(&cap) {
        return None;
    }
    let remaining = (cap as u32).checked_sub(used)?;
    match encoded.checked_add(u32::from(line)) {
        Some(size) if size <= remaining => Some(Segment::Whole(size)),
        _ => Some(Segment::Clip(remaining)),
    }
}

/// The host decoded the cut UTF-8 prefix with stock replacement semantics.
/// Keep exact host code units, including literal replacements except at its end.
pub fn trim_tail(input: &[u16]) -> usize {
    input
        .iter()
        .rposition(|&unit| unit != 0xfffd)
        .map_or(0, |n| n + 1)
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::*;
    const WORDS: usize = 2048;
    static mut INPUT: [u16; WORDS] = [0; WORDS];

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> u32 {
        (&raw mut INPUT).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn field_ptr(i: u32) -> u32 {
        FIELDS
            .get(i as usize)
            .map_or(0, |field| field.as_ptr() as u32)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn field_len(i: u32) -> u32 {
        FIELDS.get(i as usize).map_or(0, |field| field.len() as u32)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn layout(facts: u32) -> i32 {
        receipt_fields(facts).map_or(-1, |fields| fields as i32)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn budget(max: f64) -> f64 {
        byte_budget(max)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn offer(used: u32, encoded: u32, cap: f64, line: u32) -> i32 {
        if line > 1 {
            return i32::MIN;
        }
        match segment(used, encoded, cap, line == 1) {
            Some(Segment::Whole(n)) => n as i32,
            Some(Segment::Clip(n)) => -(n as i32) - 1,
            None => i32::MIN,
        }
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn trim(size: u32) -> i32 {
        let size = size as usize;
        if size > WORDS {
            return -1;
        }
        // No callbacks or threads; the host cannot alias our temporary input.
        let raw = (&raw mut INPUT).cast::<u16>();
        let n = trim_tail(unsafe { core::slice::from_raw_parts(raw, size) });
        unsafe { core::ptr::write_bytes(raw, 0, size) };
        n as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_fields_preserve_optional_facts_and_known_outcome() {
        let status = receipt_fields(HEAD | SCOPED).unwrap();
        assert_ne!(status & (1 << 5), 0);
        assert_eq!(status & (1 << 14 | 1 << 15), 0);
        assert_eq!(status & (OK | TASK_SUMMARY), OK | TASK_SUMMARY);
        let error = receipt_fields(FAILURE | BASELINE).unwrap();
        assert_eq!(error & (1 << 14 | 1 << 15), 1 << 14 | 1 << 15);
        assert_eq!(error & OK, 0);
        assert_eq!(receipt_fields(0xffff), None);
    }

    #[test]
    fn complete_and_clipped_receipts_keep_exact_tail_semantics() {
        assert_eq!(byte_budget(f64::NAN), 1048576.0);
        assert_eq!(byte_budget(-0.0), 1000.0);
        assert_eq!(byte_budget(1000.25), 1000.25);
        assert_eq!(segment(0, 999, 1000.25, true), Some(Segment::Whole(1000)));
        assert_eq!(segment(0, 1000, 1000.25, true), Some(Segment::Clip(1000)));
        assert_eq!(segment(0, 1000, 1000.25, false), Some(Segment::Whole(1000)));
        assert_eq!(segment(1000, 1, 1000.25, true), Some(Segment::Clip(0)));
        assert_eq!(trim_tail(&[0xfffd, 0xd83d, 0xfffd, 0xfffd]), 2);
        assert_eq!(trim_tail(&[0xfffd; 17]), 0);
    }
}
