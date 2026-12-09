//! Canonical Snapshot action over an independently authorized native read grant.
//! Its portable, import-free projections cannot access files or create grants.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod action;
pub mod manifest;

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
    fn label(id: u32) -> Option<&'static str> {
        let id = id as usize;
        MANIFESTS
            .get(id)
            .copied()
            .or_else(|| HINTS.get(id.checked_sub(MANIFESTS.len())?).map(|(s, _)| *s))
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
    pub extern "C" fn hint_count() -> u32 {
        HINTS.len() as u32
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
    pub extern "C" fn hint_mask(observed: u32) -> u32 {
        hints_mask(observed)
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
    // Twice the omission count plus the truncation bit is exact through
    // the maximum JS array length (2^32 - 1).
    #[unsafe(no_mangle)]
    pub extern "C" fn page_receipt(total: u32, kept: u32, truncated: u32) -> f64 {
        if truncated > 1 {
            return -1.0;
        }
        page(total, kept, truncated == 1).map_or(-1.0, |p| {
            f64::from(p.omitted) * 2.0 + f64::from(p.truncated)
        })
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
