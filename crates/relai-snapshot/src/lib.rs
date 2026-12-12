//! Canonical Snapshot action over an independently authorized native read grant.
//! Its portable, import-free projections cannot access files or create grants.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod action;
pub mod manifest;
pub mod project_profile;
pub mod stock;
#[cfg(target_os = "linux")]
pub mod normal;

pub const MANIFESTS: [&str; 10] = [
    "package.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "pyproject.toml",
    "requirements.txt",
    "Cargo.toml",
    "go.mod",
    "pubspec.yaml",
    "Makefile",
];
const HINTS: [(&str, u32); 5] = [
    ("Node/JavaScript/TypeScript project", 1 << 0),
    ("Python project", (1 << 4) | (1 << 5)),
    ("Rust project", 1 << 6),
    ("Go project", 1 << 7),
    ("Flutter/Dart project", 1 << 8),
];

/// Only successfully observed manifests establish languages. Lockfiles alone
/// have never established project hints in Snapshot (unlike Workspace Profile).
pub fn hints_mask(observed: u32) -> u32 {
    HINTS.iter().enumerate().fold(0, |mask, (i, (_, matches))| {
        mask | (u32::from(observed & matches != 0) << i)
    })
}
pub fn hints(observed: u32) -> impl Iterator<Item = &'static str> {
    let mask = hints_mask(observed);
    HINTS
        .iter()
        .enumerate()
        .filter_map(move |(i, (text, _))| (mask & (1 << i) != 0).then_some(*text))
}

const MAX_PAGE: u32 = 4096;
pub const EMPTY_ARRAY_BYTES: u32 = 2;
/// Use the caller's actual serialized item byte length, not its raw path
/// length. Stop at the first item which cannot fit (never skip a long path).
pub fn offer(used: u32, encoded: u32) -> Option<u32> {
    if !(EMPTY_ARRAY_BYTES..=MAX_PAGE).contains(&used) || encoded == 0 {
        return None;
    }
    used.checked_add(u32::from(used != EMPTY_ARRAY_BYTES))?
        .checked_add(encoded)
        .filter(|n| *n <= MAX_PAGE)
}
pub struct FilePage {
    pub omitted: u32,
    pub truncated: bool,
}
pub fn page(total: u32, kept: u32, tree_truncated: bool) -> Option<FilePage> {
    let omitted = total.checked_sub(kept)?;
    Some(FilePage {
        omitted,
        truncated: tree_truncated || omitted != 0,
    })
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::*;
    const RECEIPT_BYTES: usize = 4096;
    static mut RECEIPT: [u8; RECEIPT_BYTES] = [0; RECEIPT_BYTES];

    fn label(id: u32) -> Option<&'static str> {
        let index = id as usize;
        MANIFESTS.get(index).copied().or_else(|| {
            let index = index.checked_sub(MANIFESTS.len())?;
            project_profile::hint_label(index).or_else(|| {
                let index = index.checked_sub(project_profile::PROFILE_HINT_COUNT)?;
                project_profile::CHECK_HINT_TERMS.get(index).copied()
            })
        })
    }
    fn write_receipt(value: impl FnOnce(&mut [u8]) -> i32) -> i32 {
        // No callback, threads, or aliased borrows. Host decodes each receipt
        // synchronously before calling another export.
        value(unsafe {
            core::slice::from_raw_parts_mut((&raw mut RECEIPT).cast::<u8>(), RECEIPT_BYTES)
        })
    }
    fn encode(value: &serde_json::Value) -> i32 {
        write_receipt(|out| {
            let cap = out.len();
            let mut tail = out;
            if serde_json::to_writer(&mut tail, value).is_err() {
                return -1;
            }
            (cap - tail.len()) as i32
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn manifest_count() -> u32 {
        MANIFESTS.len() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn label_ptr(id: u32) -> u32 {
        label(id).map_or(0, |s| s.as_ptr() as u32)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn label_len(id: u32) -> u32 {
        label(id).map_or(0, |s| s.len() as u32)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn profile_hint_count() -> u32 {
        project_profile::PROFILE_HINT_COUNT as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn profile_hint_mask(observed: u32) -> u32 {
        project_profile::hint_mask(observed)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn check_hint_term_count() -> u32 {
        project_profile::CHECK_HINT_TERMS.len() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn check_hint_selected(observed: u32) -> u32 {
        u32::from(project_profile::check_hint_selected(observed))
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn page_start() -> u32 {
        EMPTY_ARRAY_BYTES
    }
    // Zero is never the size of a JSON array. It denotes stop.
    #[unsafe(no_mangle)]
    pub extern "C" fn page_offer(used: u32, encoded: u32) -> u32 {
        offer(used, encoded).unwrap_or(0)
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn receipt_ptr() -> u32 {
        (&raw mut RECEIPT).cast::<u8>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn stock_plan(
        configured: f64,
        requested: f64,
        active: u32,
        multiplier: f64,
    ) -> i32 {
        encode(&stock::observation_plan(
            configured,
            requested,
            active != 0,
            multiplier,
        ))
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn stock_receipt(
        max_entries: f64,
        budget_multiplied: u32,
        include_files: u32,
        tree_truncated: u32,
        manifest_mask: u32,
        files: u32,
        skipped: u32,
        has_git: u32,
    ) -> i32 {
        encode(&serde_json::Value::Array(stock::local_receipt(
            stock::Observed {
                max_entries,
                budget_multiplied: budget_multiplied != 0,
                include_files: include_files != 0,
                tree_truncated: tree_truncated != 0,
                manifest_mask,
                files,
                skipped,
                has_git: has_git != 0,
            },
        )))
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn connector_receipt(
        has_files: u32,
        total: u32,
        kept: u32,
        has_skipped: u32,
        skipped: u32,
        truncated: u32,
    ) -> i32 {
        match stock::connector_receipt(
            (has_files != 0).then_some((total, kept)),
            (has_skipped != 0).then_some(skipped),
            truncated != 0,
        ) {
            Some(rows) => encode(&serde_json::Value::Array(rows)),
            None => -1,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_language_hints_do_not_infer_commands_or_package_managers() {
        assert_eq!(hints((1 << 1) | (1 << 2) | (1 << 3) | (1 << 9)).count(), 0);
        assert_eq!(
            hints((1 << 4) | (1 << 5)).collect::<Vec<_>>(),
            ["Python project"]
        );
        assert_eq!(
            hints(u32::MAX).collect::<Vec<_>>(),
            [
                "Node/JavaScript/TypeScript project",
                "Python project",
                "Rust project",
                "Go project",
                "Flutter/Dart project"
            ]
        );
    }
    #[test]
    fn existing_tree_truncation_and_connector_budget_are_independent() {
        assert_eq!(offer(2, 4094), Some(4096));
        assert_eq!(offer(2, 4095), None);
        assert_eq!(offer(4090, 5), Some(4096));
        assert_eq!(offer(4090, 6), None);
        assert_eq!(offer(4090, u32::MAX), None);
        for (total, kept, prior, result) in [
            (2, 1, false, (1, true)),
            (0, 0, true, (0, true)),
            (0, 0, false, (0, false)),
            (1, 1, false, (0, false)),
        ] {
            let p = page(total, kept, prior).unwrap();
            assert_eq!((p.omitted, p.truncated), result);
        }
        assert!(page(1, 2, false).is_none());
    }
}
