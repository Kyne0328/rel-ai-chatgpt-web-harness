//! Persist the same-alias subset of the released Dashboard workspace modal.
//! HTTP cookie/host handling belongs to the caller. No project paths are opened.
use super::ConfigLocation;
use crate::{config::trim, lexical_absolute, workspace_root};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt, io,
    path::Path,
};

pub const MAX_WORKSPACE_UPSERT_BODY: usize = 128 * 1024;
const MAX_SOURCES: usize = 32;
const MAX_SOURCE_BYTES: usize = 4096;
const ALIAS_SYNTAX: &str =
    "Workspace alias must be 1-80 characters using letters, numbers, dot, underscore, or dash.";
const CREATE_SCOPE: &str = "Select each new project folder in Rel.AI before saving.";
const UPDATE_SCOPE: &str =
    "This edit cannot change the primary folder or add an unapproved source.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Create,
    Update,
}

// No aliases, paths or nested non-modal settings from another request shape.
#[derive(Default)]
struct ModalWire {
    mode: Option<String>,
    alias: Option<String>,
    original_alias: Option<String>,
    path: Option<String>,
    source_paths: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for ModalWire {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModalVisitor;
        impl<'de> Visitor<'de> for ModalVisitor {
            type Value = ModalWire;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Dashboard workspace create or update object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<ModalWire, M::Error> {
                const FIELDS: &[&str] = &[
                    "action",
                    "mode",
                    "alias",
                    "originalAlias",
                    "path",
                    "sourcePaths",
                    "enforceUniquePath",
                ];
                let mut fields = ModalWire::default();
                let mut seen = 0u8;
                while let Some(key) = map.next_key::<String>()? {
                    let index = FIELDS
                        .iter()
                        .position(|field| *field == key)
                        .ok_or_else(|| de::Error::unknown_field(&key, FIELDS))?;
                    let bit = 1u8 << index;
                    if seen & bit != 0 {
                        return Err(de::Error::duplicate_field(FIELDS[index]));
                    }
                    seen |= bit;
                    match key.as_str() {
                        "action" => {
                            let action = map.next_value::<Option<String>>()?;
                            if action.as_deref().is_some_and(|action| action != "upsert") {
                                return Err(de::Error::custom(
                                    "Only workspace upsert is supported.",
                                ));
                            }
                        }
                        "mode" => fields.mode = Some(map.next_value()?),
                        "alias" => fields.alias = Some(map.next_value()?),
                        "originalAlias" => fields.original_alias = map.next_value()?,
                        "path" => fields.path = map.next_value()?,
                        "sourcePaths" => fields.source_paths = map.next_value()?,
                        "enforceUniquePath" => {
                            // Explicit modes enforce uniqueness even if false.
                            let _: Option<bool> = map.next_value()?;
                        }
                        _ => unreachable!("validated field name"),
                    }
                }
                Ok(fields)
            }
        }
        deserializer.deserialize_map(ModalVisitor)
    }
}

pub struct DashboardWorkspaceUpsert {
    mode: Mode,
    alias: String,
    path: Option<String>,
    paths: Option<Vec<String>>,
}

impl DashboardWorkspaceUpsert {
    /// Parse bytes before any config access. Duplicate keys and fields outside
    /// the released modal subset fail rather than silently changing meaning.
    pub fn parse(bytes: &[u8]) -> Result<Self, DashboardWorkspaceError> {
        if bytes.len() > MAX_WORKSPACE_UPSERT_BODY {
            return Err(input("Workspace request is too large."));
        }
        let body: ModalWire = serde_json::from_slice(bytes)
            .map_err(|_| input("Expected a Dashboard workspace create or update request."))?;
        let mode = match body.mode.as_deref() {
            Some("create") => Mode::Create,
            Some("update") => Mode::Update,
            _ => {
                return Err(input(
                    "Expected a Dashboard workspace create or update request.",
                ));
            }
        };
        let alias = trim(body.alias.as_deref().unwrap_or_default());
        let original = trim(
            body.original_alias
                .as_deref()
                .filter(|value| !value.is_empty())
                .unwrap_or(alias),
        );
        if !valid_alias(alias) || !valid_alias(original) {
            return Err(input(ALIAS_SYNTAX));
        }
        if original != alias {
            return Err(scope("Renaming a workspace is not available here."));
        }
        let path = body
            .path
            .filter(|value| !value.is_empty())
            .map(|value| trim(&value).to_owned());
        let paths = body.source_paths.map(|paths| {
            paths
                .into_iter()
                .map(|value| trim(&value).to_owned())
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
        });
        if let Some(path) = &path {
            validate_source(path)?;
        }
        validate_source_count(paths.as_deref().unwrap_or_default())?;
        for path in paths.as_deref().unwrap_or_default() {
            validate_source(path)?;
        }
        Ok(Self {
            mode,
            alias: alias.to_owned(),
            path,
            paths,
        })
    }

    fn proposed_paths(&self, previous: &[String], cwd: &Path) -> Vec<String> {
        let mut sources = match (&self.paths, &self.path) {
            (Some(paths), _) => paths.clone(),
            (None, Some(_)) => previous.iter().skip(1).cloned().collect(),
            (None, None) => previous.to_vec(),
        };
        if let Some(path) = &self.path {
            sources.insert(0, path.clone());
        }
        let mut seen = HashSet::new();
        sources.retain(|path| seen.insert(source_key(path, cwd)));
        sources
    }

    fn requested_spellings(&self) -> impl Iterator<Item = &str> {
        self.path
            .iter()
            .chain(self.paths.iter().flatten())
            .map(String::as_str)
    }
}

/// Owner selection must arrive independently of the HTTP request. There is no
/// default approval and this is not proof of physical filesystem identity.
#[derive(Default)]
pub struct ApprovedWorkspaceSources(BTreeSet<String>);

impl ApprovedWorkspaceSources {
    pub fn from_owner_selection(
        sources: impl IntoIterator<Item = String>,
    ) -> Result<Self, DashboardWorkspaceError> {
        let mut approved = BTreeSet::new();
        for (index, path) in sources.into_iter().enumerate() {
            if index >= MAX_SOURCES {
                return Err(input("Too many workspace sources."));
            }
            let path = trim(&path);
            validate_source(path)?;
            approved.insert(path.to_owned());
        }
        Ok(Self(approved))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceUpsertErrorKind {
    Invalid,
    Conflict,
    Scope,
    Busy,
    Storage,
}

#[derive(Debug)]
pub struct DashboardWorkspaceError {
    pub kind: WorkspaceUpsertErrorKind,
    message: String,
}

impl fmt::Display for DashboardWorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DashboardWorkspaceError {}

#[cfg(target_os = "linux")]
#[derive(Debug)]
struct NativePublicationRevoked;
#[cfg(target_os = "linux")]
impl fmt::Display for NativePublicationRevoked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The local Create owner was retired before publication.")
    }
}
#[cfg(target_os = "linux")]
impl std::error::Error for NativePublicationRevoked {}

impl From<io::Error> for DashboardWorkspaceError {
    fn from(error: io::Error) -> Self {
        #[cfg(target_os = "linux")]
        if error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<super::picked_directory::SelectionChanged>())
            .is_some()
        {
            return scope("Choose the project folder again before saving.");
        }
        #[cfg(target_os = "linux")]
        if error.get_ref().is_some_and(|cause| cause.is::<NativePublicationRevoked>()) {
            return scope("Choose the project folder again before saving.");
        }
        if error.kind() == io::ErrorKind::WouldBlock {
            problem(WorkspaceUpsertErrorKind::Busy, "Configuration is busy.")
        } else {
            problem(
                WorkspaceUpsertErrorKind::Storage,
                "The local configuration could not be saved.",
            )
        }
    }
}

fn problem(kind: WorkspaceUpsertErrorKind, message: impl Into<String>) -> DashboardWorkspaceError {
    DashboardWorkspaceError {
        kind,
        message: message.into(),
    }
}

fn input(message: impl Into<String>) -> DashboardWorkspaceError {
    problem(WorkspaceUpsertErrorKind::Invalid, message)
}

fn scope(message: &'static str) -> DashboardWorkspaceError {
    problem(WorkspaceUpsertErrorKind::Scope, message)
}

fn conflict(message: impl Into<String>) -> DashboardWorkspaceError {
    problem(WorkspaceUpsertErrorKind::Conflict, message)
}

#[derive(Debug)]
pub struct DashboardWorkspaceMetadata {
    pub alias: String,
    pub path: String,
    pub source_paths: Vec<String>,
}

/// Release envelope with a single persisted metadata projection. Intentionally
/// excludes repository discovery, capabilities, and the raw config document.
#[derive(Debug)]
pub struct DashboardWorkspaceSaved {
    config_path: String,
    workspace: DashboardWorkspaceMetadata,
    normalized_row: Value,
}

impl DashboardWorkspaceSaved {
    pub fn workspace(&self) -> &DashboardWorkspaceMetadata {
        &self.workspace
    }

    /// Exact normalized row from the successful configuration transaction.
    /// The private Dashboard event projection, not the HTTP reply, uses it.
    pub fn committed_row(&self) -> &Value {
        &self.normalized_row
    }

    pub fn to_json(&self) -> Value {
        let DashboardWorkspaceMetadata {
            alias,
            path,
            source_paths,
        } = &self.workspace;
        json!({
            "ok": true,
            "changed": [format!("workspaces.{alias}")],
            "renamedFrom": "",
            "message": format!("Saved workspace '{alias}'."),
            "configPath": self.config_path,
            "config": {"workspaces": [{"alias": alias, "path": path, "sourcePaths": source_paths}]}
        })
    }
}

impl ConfigLocation {
    pub fn dashboard_workspace_upsert(
        &self,
        request: &DashboardWorkspaceUpsert,
        approved: &ApprovedWorkspaceSources,
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_upsert_checked(request, approved, || Ok(()))
    }

    /// The ordinary Dashboard admits no new source here. Observe only its
    /// existing primary publication, never the backup or an early failure.
    pub fn dashboard_workspace_upsert_observing_primary(
        &self,
        request: &DashboardWorkspaceUpsert,
        primary_published: impl FnOnce(),
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_upsert_witnessed(
            request, &ApprovedWorkspaceSources::default(), || Ok(()), || Ok(()), || {}, primary_published,
        )
    }

    /// Metadata-only publication for one consumed native Add Project choice.
    /// Approval/session binding must already have been checked by the caller.
    #[cfg(target_os = "linux")]
    pub fn dashboard_workspace_create_pinned(
        &self,
        request: &DashboardWorkspaceUpsert,
        selected: super::picked_directory::PickedDirectory,
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_create_pinned_while(request, selected, || true)
    }

    /// Managed native callers revalidate the private owner during the same
    /// locked config transaction as the physical selected-directory check.
    #[cfg(target_os = "linux")]
    pub fn dashboard_workspace_create_pinned_while(
        &self,
        request: &DashboardWorkspaceUpsert,
        selected: super::picked_directory::PickedDirectory,
        owner_current: impl Fn() -> bool,
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_create_pinned_while_observing(
            request, selected, owner_current, || {}, || {},
        )
    }

    #[cfg(target_os = "linux")]
    pub fn dashboard_workspace_create_pinned_while_observing(
        &self,
        request: &DashboardWorkspaceUpsert,
        selected: super::picked_directory::PickedDirectory,
        owner_current: impl Fn() -> bool,
        primary_attempted: impl FnOnce(),
        primary_published: impl FnOnce(),
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        let path = selected.selected_path();
        if request.mode != Mode::Create
            || request.path.as_deref() != Some(path)
            || !request
                .paths
                .as_deref()
                .is_some_and(|paths| paths == [path])
        {
            return Err(scope(CREATE_SCOPE));
        }
        let approved = ApprovedWorkspaceSources::from_owner_selection([path.to_owned()])?;
        // The descriptors live through the file publication, not just the
        // modal response or an unlocked snapshot.
        self.dashboard_workspace_upsert_witnessed(request, &approved, || {
            if !owner_current() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "The local Create owner is no longer active."));
            }
            selected.require_current()
        }, || Ok(()), primary_attempted, primary_published)
    }

    /// Rotating-modal writer: adjudicate the independently owned one-use
    /// modal at the first actual publication. Keep physical selection and
    /// snapshot rechecks for every file, including after that decision.
    #[cfg(target_os = "linux")]
    pub fn dashboard_workspace_create_pinned_at_publication(
        &self,
        request: &DashboardWorkspaceUpsert,
        selected: super::picked_directory::PickedDirectory,
        can_start: impl FnOnce() -> bool,
        claim_publication: impl FnOnce() -> bool,
        primary_attempted: impl FnOnce(),
        primary_published: impl FnOnce(),
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        let path = selected.selected_path();
        if request.mode != Mode::Create || request.path.as_deref() != Some(path)
            || !request.paths.as_deref().is_some_and(|paths| paths == [path])
        { return Err(scope(CREATE_SCOPE)); }
        if !can_start() { return Err(scope(CREATE_SCOPE)); }
        let approved = ApprovedWorkspaceSources::from_owner_selection([path.to_owned()])?;
        self.dashboard_workspace_upsert_witnessed(
            request, &approved, || selected.require_current(),
            || if claim_publication() { Ok(()) }
               else { Err(io::Error::new(io::ErrorKind::PermissionDenied, NativePublicationRevoked)) },
            primary_attempted, primary_published,
        )
    }

    fn dashboard_workspace_upsert_checked(
        &self,
        request: &DashboardWorkspaceUpsert,
        approved: &ApprovedWorkspaceSources,
        verify: impl Fn() -> io::Result<()>,
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_upsert_with_gate(request, approved, verify, || Ok(()))
    }

    fn dashboard_workspace_upsert_with_gate(
        &self,
        request: &DashboardWorkspaceUpsert,
        approved: &ApprovedWorkspaceSources,
        verify: impl Fn() -> io::Result<()>,
        admit_publication: impl FnOnce() -> io::Result<()>,
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        self.dashboard_workspace_upsert_witnessed(request, approved, verify, admit_publication, || {}, || {})
    }

    fn dashboard_workspace_upsert_witnessed(
        &self,
        request: &DashboardWorkspaceUpsert,
        approved: &ApprovedWorkspaceSources,
        verify: impl Fn() -> io::Result<()>,
        admit_publication: impl FnOnce() -> io::Result<()>,
        primary_attempted: impl FnOnce(),
        primary_published: impl FnOnce(),
    ) -> Result<DashboardWorkspaceSaved, DashboardWorkspaceError> {
        let alias = request.alias.as_str();
        if request.mode == Mode::Create {
            let incoming = request.proposed_paths(&[], self.cwd());
            require_sources(&incoming)?;
            if request
                .requested_spellings()
                .any(|path| !approved.0.contains(path))
            {
                return Err(scope(CREATE_SCOPE));
            }
        }
        let normalized = self.edit_workspace_config_witnessed(
            true,
            |base| {
                let workspaces = base["workspaces"].as_object_mut().expect("normalized map");
                let current = workspaces.get(alias);
                if request.mode == Mode::Create && (current.is_some() || inherited_alias(alias)) {
                    return Err(conflict(format!("Workspace '{alias}' already exists.")));
                }
                if request.mode == Mode::Update && current.is_none() {
                    return Err(conflict(format!("Workspace '{alias}' is not configured.")));
                }
                let previous = current.map_or_else(Vec::new, source_list);
                let sources = request.proposed_paths(&previous, self.cwd());
                require_sources(&sources)?;
                if request.mode == Mode::Update
                    && (sources.first() != previous.first()
                        || request
                            .requested_spellings()
                            .any(|path| !previous.iter().any(|old| old == path)))
                {
                    return Err(scope(UPDATE_SCOPE));
                }
                let keys = sources
                    .iter()
                    .map(|path| source_key(path, self.cwd()))
                    .collect::<Vec<_>>();
                let mut clashes = HashMap::<&str, &str>::new();
                for (other, value) in workspaces
                    .iter()
                    .filter(|(other, _)| other.as_str() != alias)
                {
                    for path in persisted_paths(value) {
                        let key = source_key(path, self.cwd());
                        if let Some(requested) = keys.iter().find(|request| **request == key) {
                            clashes.entry(requested).or_insert(other);
                        }
                    }
                }
                for candidate in &keys {
                    if let Some(other) = clashes.get(candidate.as_str()) {
                        return Err(conflict(if valid_alias(other) {
                            format!("Project folder is already configured as workspace '{other}'.")
                        } else {
                            "Project folder is already configured as another workspace.".into()
                        }));
                    }
                }
                let workspace = workspaces.entry(alias).or_insert_with(|| json!({}));
                workspace["path"] = json!(sources[0]);
                workspace["sourcePaths"] = json!(sources);
                Ok(())
            },
            verify,
            admit_publication,
            primary_attempted,
            primary_published,
        )?;
        let saved = &normalized["workspaces"][alias];
        Ok(DashboardWorkspaceSaved {
            config_path: self.config_path().to_string_lossy().into_owned(),
            normalized_row: saved.to_owned(),
            workspace: DashboardWorkspaceMetadata {
                alias: alias.to_owned(),
                path: saved["path"].as_str().expect("normalized path").to_owned(),
                source_paths: source_list(saved),
            },
        })
    }
}

fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 80
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn inherited_alias(alias: &str) -> bool {
    matches!(
        alias,
        "__proto__"
            | "constructor"
            | "__defineGetter__"
            | "__defineSetter__"
            | "hasOwnProperty"
            | "__lookupGetter__"
            | "__lookupSetter__"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toString"
            | "valueOf"
            | "toLocaleString"
    )
}

pub(super) fn validate_source(path: &str) -> Result<(), DashboardWorkspaceError> {
    if !Path::new(path).is_absolute() {
        return Err(input("Workspace paths must be absolute."));
    }
    if path.len() > MAX_SOURCE_BYTES || path.chars().any(char::is_control) {
        return Err(input("Invalid workspace source path."));
    }
    workspace_root(path, "Workspace path").map_err(input)?;
    Ok(())
}

fn validate_source_count(sources: &[String]) -> Result<(), DashboardWorkspaceError> {
    if sources.len() > MAX_SOURCES {
        return Err(input("Too many workspace sources."));
    }
    Ok(())
}

fn require_sources(sources: &[String]) -> Result<(), DashboardWorkspaceError> {
    if sources.is_empty() {
        return Err(input("At least one workspace path is required."));
    }
    validate_source_count(sources)?;
    for path in sources {
        validate_source(path)?;
    }
    Ok(())
}

fn source_list(workspace: &Value) -> Vec<String> {
    persisted_paths(workspace).map(str::to_owned).collect()
}

fn persisted_paths(workspace: &Value) -> impl Iterator<Item = &str> {
    workspace["sourcePaths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn source_key(path: &str, cwd: &Path) -> String {
    // Path comparison matches the release's lexical POSIX duplicate check.
    // Ownership membership above deliberately uses exact spelling instead.
    lexical_absolute(&cwd.join(path))
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_owned()
}

#[cfg(test)]
#[path = "dashboard_workspace_tests.rs"]
mod tests;
