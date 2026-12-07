//! Request workspace strings name an already-held capability. They are never
//! used to open a root, resolve a path, or expand a file or directory grant.
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    path::{Component, Path},
};

#[derive(Default)]
pub(crate) struct OwnerWorkspaceSelectors([Option<String>; 2]);

impl OwnerWorkspaceSelectors {
    pub(crate) fn new(spellings: [&str; 2]) -> Self {
        Self(spellings.map(|path| {
            let candidate = Path::new(path);
            (path == relai_config_domain::config::trim(path)
                && safe(path)
                && candidate.is_absolute()
                && !candidate
                    .components()
                    .any(|part| part == Component::ParentDir))
            .then(|| path.to_owned())
        }))
    }

    pub(crate) fn admit<'a>(
        &self,
        alias: &str,
        args: &'a Map<String, Value>,
    ) -> Option<Cow<'a, Map<String, Value>>> {
        let raw = args.get("workspace")?.as_str()?;
        if !safe(raw) {
            return None;
        }
        if raw == alias {
            return Some(Cow::Borrowed(args));
        }
        let name = relai_config_domain::config::trim(raw);
        if name != alias && !self.0.iter().flatten().any(|known| name == known) {
            return None;
        }
        let mut admitted = args.clone();
        admitted.insert("workspace".into(), Value::String(alias.into()));
        Some(Cow::Owned(admitted))
    }
}

fn safe(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1000 && !value.chars().any(|c| c.is_control() ||
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
