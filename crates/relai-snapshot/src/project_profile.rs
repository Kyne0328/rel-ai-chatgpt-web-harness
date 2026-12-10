//! Display-only project metadata over already observed manifests and command facts.
//! These functions cannot admit a path, read a file, or select an executable.

const MANAGER_HINTS: [(&str, u32); 3] = [
    ("Likely package manager: pnpm", 1 << 1),
    ("Likely package manager: yarn", 1 << 2),
    ("Likely package manager: npm", 1 << 3),
];

pub const PROFILE_HINT_COUNT: usize = super::HINTS.len() + MANAGER_HINTS.len();

/// Stock Profile places the winning lockfile hint immediately after Node, if present.
pub fn hint_label(index: usize) -> Option<&'static str> {
    match index {
        0 => Some(super::HINTS[0].0),
        1..=3 => Some(MANAGER_HINTS[index - 1].0),
        _ => super::HINTS
            .get(index - MANAGER_HINTS.len())
            .map(|row| row.0),
    }
}

pub fn hint_mask(observed: u32) -> u32 {
    let languages = super::hints_mask(observed);
    let manager = MANAGER_HINTS
        .iter()
        .position(|(_, requires)| observed & requires != 0)
        .map_or(0, |i| 1 << (i + 1));
    (languages & 1) | ((languages & !1) << MANAGER_HINTS.len()) | manager
}

/// This vocabulary is deliberately case-sensitive and substring-based, like the
/// existing display hint. It is not validation eligibility or process policy.
pub const CHECK_HINT_TERMS: [&str; 7] = [
    "test", "analyse", "analyze", "lint", "check", "vet", "build",
];

/// The host observes occurrences in each admitted command key/display value;
/// the projection sees only flags, not command text, names, or paths.
pub fn check_hint_selected(observed: u32) -> bool {
    observed & ((1 << CHECK_HINT_TERMS.len()) - 1) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints(manifests: &[&str]) -> Vec<&'static str> {
        let observed = super::super::MANIFESTS
            .iter()
            .enumerate()
            .filter(|(_, name)| manifests.contains(name))
            .fold(0, |bits, (i, _)| bits | (1 << i));
        let mask = hint_mask(observed);
        (0..PROFILE_HINT_COUNT)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| hint_label(i).unwrap())
            .collect()
    }

    #[test]
    fn project_profile_keeps_order_and_stock_lockfile_precedence() {
        assert_eq!(
            hints(&super::super::MANIFESTS),
            [
                "Node/JavaScript/TypeScript project",
                "Likely package manager: pnpm",
                "Python project",
                "Rust project",
                "Go project",
                "Flutter/Dart project"
            ]
        );
        assert_eq!(
            hints(&["yarn.lock", "package-lock.json"]),
            ["Likely package manager: yarn"]
        );
        assert_eq!(
            hints(&["package-lock.json"]),
            ["Likely package manager: npm"]
        );
        assert!(hints(&["bun.lockb", ".csproj", "Makefile"]).is_empty());
        assert_eq!(hint_label(PROFILE_HINT_COUNT), None);
    }

    #[test]
    fn check_hint_only_accepts_observed_vocabulary() {
        assert!(!check_hint_selected(0));
        for i in 0..CHECK_HINT_TERMS.len() {
            assert!(check_hint_selected(1 << i));
        }
        assert!(!check_hint_selected(1 << CHECK_HINT_TERMS.len()));
    }
}
