use std::path::{Component, Path, PathBuf};

const SYSTEM_ROOTS: &[&str] = &[
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "Users",
    "etc",
    "usr",
    "bin",
    "sbin",
    "var",
    "tmp",
    "home",
    "System",
    "Library",
    "Applications",
];

/// Normalize a candidate as a path, without resolving symlinks or granting access.
/// Actual operations must use a separate, canonical containment check.
pub fn lexical_absolute(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn workspace_root(raw: &str, label: &str) -> Result<PathBuf, String> {
    let text = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return Err(format!("{label} is required."));
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err(format!("{label} must be absolute."));
    }
    let resolved = lexical_absolute(path);
    let root = resolved.ancestors().last().unwrap_or(&resolved);
    let key = |p: &Path| {
        let value = p.to_string_lossy();
        let trimmed = value.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            value.to_lowercase()
        } else {
            trimmed.to_lowercase()
        }
    };
    let normalized = key(&resolved);
    if normalized == key(root)
        || SYSTEM_ROOTS
            .iter()
            .any(|name| normalized == key(&root.join(name)))
    {
        return Err(format!(
            "Unsafe workspace path refused: {}. Choose a project directory, not a system root.",
            resolved.display()
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn lexical_normalization_and_protected_roots() {
        assert_eq!(
            workspace_root(" /tmp/a/../b/ ", "Workspace path").unwrap(),
            Path::new("/tmp/b")
        );
        for unsafe_root in ["/", "/usr/", "/USERS", "/tmp/x/..", "/../../etc"] {
            assert!(
                workspace_root(unsafe_root, "Workspace path")
                    .unwrap_err()
                    .contains("Unsafe workspace")
            );
        }
        assert_eq!(
            workspace_root("repo", "Project").unwrap_err(),
            "Project must be absolute."
        );
        assert_eq!(
            workspace_root("  ", "Project").unwrap_err(),
            "Project is required."
        );
    }
}

// The fixture lane verifies the Linux baseline. Locale-sensitive ordering and Windows
// drive, UNC and extended-path canonical forms require native OS-specific checks.
pub fn alias_sort(list: &mut [String]) {
    list.sort_by(|l, r| {
        l.to_lowercase()
            .cmp(&r.to_lowercase())
            .then_with(|| r.cmp(l))
    });
}
