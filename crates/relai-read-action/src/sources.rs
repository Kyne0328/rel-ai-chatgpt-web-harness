//! Only the Read action interprets a qualified source label. It never
//! constructs a filesystem path from the prefix or searches another root.
pub(crate) const READ_ONLY: &str =
    "Secondary source folders are read-only context. Edit files in the primary repository only.";

pub(crate) fn qualified(label: &str) -> Option<(usize, &str)> {
    let (number, relative) = label.strip_prefix("source:")?.split_once('/')?;
    if label.len() > 1000
        || number.is_empty()
        || number.starts_with('0')
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let number = number.parse::<usize>().ok()?;
    (number >= 2 && crate::ordinary_navigation_label(relative)).then_some((number, relative))
}

/// Parse an installed display selector, not a grant: the core syntax and
/// protected-path checks are shared with standalone Read. The package supports
/// only numbered secondary sources and bounded ordinary suffixes. Nothing
/// derives a root, searches the filesystem, or opens this returned suffix.
#[cfg(target_os = "linux")]
pub fn installed_secondary_suffix(label: &str) -> Option<&str> {
    let (id, suffix) = qualified(label)?;
    (id <= 1_000
        && suffix.len() <= 512
        && suffix.split('/').count() <= 8
        && suffix.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 128
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }))
    .then_some(suffix)
}

#[cfg(target_os = "linux")]
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
pub(crate) struct Sources {
    pub(crate) all: BTreeSet<String>,
    roots: BTreeMap<usize, File>,
}

#[cfg(target_os = "linux")]
impl Sources {
    pub(crate) fn pin(
        primary: &Path,
        configured: &[PathBuf],
        primary_labels: &BTreeSet<String>,
        qualified_labels: BTreeSet<String>,
    ) -> Result<Option<Self>, &'static str> {
        if qualified_labels.is_empty() {
            return Ok(None);
        }
        let error = "Secondary Read source unavailable.";
        // Config normalization supplies the ordered source entries used by the
        // JS workspace source contract. Never shift or silently skip an entry.
        if configured.first().map(PathBuf::as_path) != Some(primary) {
            return Err(error);
        }
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();
        for raw in configured {
            if !raw.is_absolute()
                || raw
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(error);
            }
            let normalized = relai_config_domain::lexical_absolute(raw);
            if seen.insert(normalized.clone()) {
                ordered.push(normalized);
            }
        }
        let mut roots = BTreeMap::new();
        for label in &qualified_labels {
            let (number, _) = qualified(label).ok_or(error)?;
            if let std::collections::btree_map::Entry::Vacant(slot) = roots.entry(number) {
                let raw = ordered.get(number - 1).ok_or(error)?;
                let path = relai_config_domain::workspace_root(
                    raw.to_str().ok_or(error)?,
                    "Secondary Read source",
                )
                .map_err(|_| error)?;
                slot.insert(crate::linux::pin(&path).map_err(|_| error)?);
            }
        }
        let mut all = qualified_labels;
        all.extend(primary_labels.iter().cloned());
        Ok(Some(Self { all, roots }))
    }

    pub(crate) fn file<'a>(&'a self, requested: &str) -> Option<(&'a File, &'a str)> {
        let held = self.all.get(requested)?;
        let (number, relative) = qualified(held)?;
        Some((self.roots.get(&number)?, relative))
    }
}
