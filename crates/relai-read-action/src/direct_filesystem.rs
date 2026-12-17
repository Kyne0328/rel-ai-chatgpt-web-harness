//! The installed host opts into non-Workspace Read explicitly. A selected
//! root chooses a scope inside that host permission; it cannot create the
//! permission. The same descriptor Read is used for text/range/directory I/O.
use super::{
    Collection, HeldSource, ReadBudget, directory_walk, handler, profile_path, read_entry,
};
use relai_config_domain::{config::trim, lexical_absolute};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

pub const DIRECT_ALIAS: &str = "@filesystem";
const ROOT_REQUIRED: &str = "DIRECT_FILESYSTEM_ROOT_REQUIRED";
const ROOT_UNAVAILABLE: &str = "DIRECT_FILESYSTEM_ROOT_UNAVAILABLE";
const OUTSIDE: &str = "DIRECT_FILESYSTEM_PATH_OUTSIDE_ROOT";
const SENSITIVE: &str = "SENSITIVE_PATH_RESTRICTED";
const SENSITIVE_ITEM: &str = "Path touches a blocked sensitive path.";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";

/// Private to one admitted call. No descriptor, serializer, path getter, or
/// mutable scope is exposed to the transport or caller.
pub struct DirectReadScope {
    selected: PathBuf,
    held: HeldSource,
    profile: PathBuf,
    protected: BTreeSet<PathBuf>,
}

impl DirectReadScope {
    /// The native runtime must first authorize direct Read for its own
    /// authenticated principal and normalized config. Additional blocked
    /// names come only from the installed runtime's own configuration.
    /// Does not open file content or follow any path derived from a URI.
    pub fn admit(
        args: &Map<String, Value>,
        profile: &File,
        private_paths: &[PathBuf],
    ) -> Result<Self, &'static str> {
        if args.get("asResource") == Some(&Value::Bool(true)) {
            return Err("DIRECT_FILESYSTEM_RESOURCE_UNSUPPORTED");
        }
        let profile = profile_path(profile)?;
        let protected = protected_paths(&profile, private_paths)?;
        let explicit = args
            .get("root")
            .map(required_string)
            .transpose()?
            .filter(|root| !root.is_empty());
        let raw = if let Some(raw) = explicit {
            let root = Path::new(raw);
            if !root.is_absolute() {
                return Err("DIRECT_FILESYSTEM_ROOT_ABSOLUTE_REQUIRED");
            }
            root
        } else {
            let mut targets = Vec::new();
            targets_from(args, |path| {
                if !path.is_empty() {
                    targets.push(path);
                }
                Ok(())
            })?;
            if targets.is_empty()
                || targets
                    .iter()
                    .any(|target| !Path::new(target).is_absolute())
            {
                return Err(ROOT_REQUIRED);
            }
            // This installed live-profile owner is currently Linux-only.
            // Every absolute POSIX target identifies the same filesystem root.
            Path::new("/")
        };
        let selected = lexical_absolute(raw);
        if raw
            .to_str()
            .is_none_or(|p| p.chars().any(handler::unsafe_label))
        {
            return Err(ROOT_UNAVAILABLE);
        }
        if blocked(&selected, &protected) {
            return Err(SENSITIVE);
        }
        let physical = fs::canonicalize(&selected).map_err(|_| ROOT_UNAVAILABLE)?;
        if blocked(&physical, &protected) {
            return Err(SENSITIVE);
        }
        let held = HeldSource::pin(&physical).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotADirectory {
                "DIRECT_FILESYSTEM_ROOT_NOT_DIRECTORY"
            } else {
                ROOT_UNAVAILABLE
            }
        })?;
        let scope = Self {
            selected,
            held,
            profile,
            protected,
        };
        if !scope.held.still_names(&scope.selected) {
            return Err(ROOT_UNAVAILABLE);
        }
        Ok(scope)
    }

    pub fn verify(&self, profile: &File) -> Result<(), &'static str> {
        if self.held.still_names(&self.selected) && profile_path(profile)? == self.profile {
            Ok(())
        } else {
            Err(ROOT_UNAVAILABLE)
        }
    }


    /// The same selected spelling, physical directory, and private exclusions
    /// remain in custody while the installed lexical Search owner runs.
    pub fn with_search_source(
        &self,
        profile: &File,
        run: impl FnOnce(&Path, &File, &BTreeSet<PathBuf>) -> Result<Value, &'static str>,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        let result = run(&self.held.physical, &self.held.dir, &self.protected);
        self.verify(profile)?;
        result
    }


    /// Reuse the exact Read parser before an optional Work plan mutation.
    /// Only normalize labels; no file or directory bytes are opened here.
    pub fn check_text_arguments(
        &self,
        args: &Map<String, Value>,
        connector: bool,
    ) -> Result<(), &'static str> {
        handler::check_configured_arguments(&self.normalize(args)?, DIRECT_ALIAS, connector)
    }

    fn normalize(&self, args: &Map<String, Value>) -> Result<Map<String, Value>, &'static str> {
        let mut normalized = args.clone();
        normalized.remove("root");
        normalized.insert("workspace".into(), json!(DIRECT_ALIAS));
        if let Some(paths) = normalized.get_mut("paths") {
            for path in paths.as_array_mut().ok_or(INVALID)? {
                *path = json!(self.relative(required_string(path)?)?);
            }
        }
        if let Some(ranges) = normalized.get_mut("ranges") {
            for range in ranges.as_array_mut().ok_or(INVALID)? {
                let path = range
                    .as_object_mut()
                    .ok_or(INVALID)?
                    .get_mut("path")
                    .ok_or(INVALID)?;
                *path = json!(self.relative(required_string(path)?)?);
            }
        }
        Ok(normalized)
    }

    pub fn read_text(
        &self,
        args: &Map<String, Value>,
        profile: &File,
        connector: bool,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        let normalized = self.normalize(args)?;
        let mut budget = ReadBudget::default();
        let result = handler::call_configured_streaming(
            &normalized,
            DIRECT_ALIAS,
            connector,
            |path, options| {
                let label = handler::range_key(path);
                let selected = lexical_absolute(&self.held.physical.join(&label));
                if !selected.starts_with(&self.held.physical) {
                    return Err(OUTSIDE);
                }
                if blocked(&selected, &self.protected)
                    || blocked(&self.selected.join(&label), &self.protected)
                {
                    return Err(SENSITIVE_ITEM);
                }
                // A permitted ordinary in-root alias is a selector, not an I/O
                // path. Check both names and pin its physical entry without any
                // link traversal. Recheck the original spelling before release.
                let physical = fs::canonicalize(&selected).map_err(|_| "File unavailable.")?;
                let observed = physical
                    .strip_prefix(&self.held.physical)
                    .map_err(|_| OUTSIDE)?;
                if blocked(&physical, &self.protected) {
                    return Err(SENSITIVE_ITEM);
                }
                let observed = observed.to_str().ok_or("File unavailable.")?;
                let result = read_entry(
                    &self.held,
                    if observed.is_empty() { "." } else { observed },
                    label,
                    options,
                    &mut budget,
                    Collection::Direct {
                        selected: &physical,
                        protected: &self.protected,
                    },
                )?;
                if !fs::canonicalize(&selected).is_ok_and(|now| now == physical) {
                    return Err("File changed while reading; retry for a consistent snapshot.");
                }
                Ok(result)
            },
        )?;
        self.verify(profile)?;
        Ok(result)
    }

    /// Use the same installed discovery order as configured Read, but anchor
    /// the project catalog to this already-admitted direct root. HOME and the
    /// extension state root are process-owned values, never request paths.
    pub fn read_named_skill(
        &self,
        args: &Map<String, Value>,
        profile: &File,
        application_version: &str,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        crate::validate_installed_skill_arguments(args, None, true)?;
        let home = relai_config_domain::ConfigLocation::from_process()
            .map_err(|_| ROOT_UNAVAILABLE)?
            .home()
            .to_owned();
        let requested = args
            .get("skill")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        let max_bytes = args
            .get("maxBytes")
            .and_then(Value::as_f64)
            .map(|value| value as usize)
            .unwrap_or(crate::MAX_INSTALLED_NAMED_SKILL_BYTES);
        let result = crate::call_installed_named_skill(
            &self.held.physical.join(".agents/skills"),
            &self.profile.join("extensions"),
            &home.join(".agents/skills"),
            application_version,
            DIRECT_ALIAS,
            requested,
            max_bytes,
        )?
        .ok_or("Project skill unavailable.")?;
        self.verify(profile)?;
        Ok(result)
    }

    fn relative(&self, raw: &str) -> Result<String, &'static str> {
        if raw.is_empty() || raw.chars().any(handler::unsafe_label) {
            return Err(INVALID);
        }
        let path = Path::new(raw);
        let absolute;
        let relative = if path.is_absolute() {
            absolute = lexical_absolute(path);
            absolute
                .strip_prefix(&self.selected)
                .map_err(|_| OUTSIDE)?
                .to_str()
                .ok_or(INVALID)?
        } else {
            raw
        };
        let slash = if relative.is_empty() {
            ".".into()
        } else {
            relative.replace('\\', "/")
        };
        if slash.starts_with('/')
            || slash.starts_with("..")
            || slash.contains(':')
            || slash.encode_utf16().count() > 512
            || slash.split('/').any(|part| part.is_empty() || part == "..")
        {
            return Err(OUTSIDE);
        }
        Ok(slash)
    }
}

fn required_string(value: &Value) -> Result<&str, &'static str> {
    value.as_str().map(trim).ok_or(INVALID)
}

fn targets_from<'a>(
    args: &'a Map<String, Value>,
    mut on_target: impl FnMut(&'a str) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if let Some(paths) = args.get("paths") {
        for path in paths.as_array().ok_or(INVALID)? {
            on_target(required_string(path)?)?;
        }
    }
    if let Some(ranges) = args.get("ranges") {
        for range in ranges.as_array().ok_or(INVALID)? {
            on_target(required_string(range.get("path").ok_or(INVALID)?)?)?;
        }
    }
    Ok(())
}

pub(crate) fn protected_paths(
    profile: &Path,
    private_paths: &[PathBuf],
) -> Result<BTreeSet<PathBuf>, &'static str> {
    let mut protected = BTreeSet::new();
    for path in private_paths
        .iter()
        .map(PathBuf::as_path)
        .chain(std::iter::once(profile))
    {
        if !path.is_absolute() {
            return Err(ROOT_UNAVAILABLE);
        }
        protected.insert(lexical_absolute(path));
        match fs::canonicalize(path) {
            Ok(physical) => {
                protected.insert(physical);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(ROOT_UNAVAILABLE),
        }
    }
    for path in ["/proc", "/sys", "/dev"] {
        protected.insert(PathBuf::from(path));
    }
    Ok(protected)
}

/// Upload preserves the content-aware stock decision in its one-shot
/// effect host. These are independent private-owner fences at pin time.
pub(crate) fn upload_private(absolute: &Path, protected: &BTreeSet<PathBuf>) -> bool {
    let Some(path) = absolute.to_str() else { return true; };
    path.chars().any(handler::unsafe_label) || path.contains('\\')
        || protected.iter().any(|root| absolute.starts_with(root))
        || path.split('/').any(|part| matches!(
            part.to_ascii_lowercase().as_str(),
            ".git" | ".relai" | ".rel-ai-mcp" | ".rel-ai-mcp-state"
        ))
}

pub(crate) fn blocked(absolute: &Path, protected: &BTreeSet<PathBuf>) -> bool {
    let Some(path) = absolute.to_str() else {
        return true;
    };
    if path.chars().any(handler::unsafe_label) || path.contains('\\') {
        return true;
    }
    protected.iter().any(|root| absolute.starts_with(root))
        || directory_walk::protected(path)
        || path.split('/').any(|part| {
            directory_walk::protected(part)
                || matches!(
                    part.to_ascii_lowercase().as_str(),
                    ".relai" | ".rel-ai-mcp" | ".rel-ai-mcp-state"
                )
        })
}
