//! Unregistered, pure Linux Add Project contract. This accepts the released
//! Add submit shape, not proof of a renderer gesture or visible modal. Actual
//! trusted view/session/transport admission and serialized commit are separate.

use super::folder_approval::{
    FolderApproval, FolderApprovalError, NativeFolderResult, PickerTicket, VerifiedDashboardSession,
};
use relai_rust::{
    lexical_absolute,
    normal_config::dashboard_workspace::{
        DashboardWorkspaceMetadata, DashboardWorkspaceUpsert, MAX_WORKSPACE_UPSERT_BODY,
    },
};
use serde_json::Value;
use std::{path::Path, time::Instant};

const MAX_FOLDER_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddProjectError {
    InvalidBody,
    NotAdd,
    NoCurrentChoice,
    InvalidSnapshot,
    AliasConflict,
    SourceConflict,
}

pub struct AddProjectIntent {
    alias: String,
    raw_path: String,
}

impl AddProjectIntent {
    pub(super) fn owned_alias(alias: &str) -> bool {
        (1..=80).contains(&alias.len())
            && alias.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.'|b'_'|b'-'))
            && !inherited_alias(alias)
    }

    /// Build the exact existing single-folder Create request from the user's
    /// checked native alias and the service-held physical pin only.
    pub(super) fn from_owned_selection(alias: &str, selected_by_service: &str)
        -> Result<(Self, DashboardWorkspaceUpsert), AddProjectError> {
        if !Self::owned_alias(alias) {
            return Err(AddProjectError::InvalidBody);
        }
        let bytes = serde_json::to_vec(&serde_json::json!({
            "action":"upsert","mode":"create","originalAlias":alias,"alias":alias,
            "path":selected_by_service,"sourcePaths":[selected_by_service],"enforceUniquePath":true
        })).map_err(|_| AddProjectError::InvalidBody)?;
        let intent=Self::parse(&bytes)?;
        let request=DashboardWorkspaceUpsert::parse(&bytes)
            .map_err(|_|AddProjectError::InvalidBody)?;
        Ok((intent,request))
    }

    pub fn parse(body: &[u8]) -> Result<Self, AddProjectError> {
        if body.len() > MAX_WORKSPACE_UPSERT_BODY {
            return Err(AddProjectError::InvalidBody);
        }
        // Reuse the released duplicate-rejecting visitor and lexical path /
        // protected-root policy. Never use its normalized paths for approval.
        DashboardWorkspaceUpsert::parse(body).map_err(|_| AddProjectError::InvalidBody)?;
        let raw: Value = serde_json::from_slice(body).map_err(|_| AddProjectError::InvalidBody)?;
        if raw["mode"].as_str() == Some("update") {
            return Err(AddProjectError::NotAdd); // released Edit and Repair
        }
        let object = raw.as_object().ok_or(AddProjectError::InvalidBody)?;
        if object.len() != 7
            || raw["action"].as_str() != Some("upsert")
            || raw["mode"].as_str() != Some("create")
            || raw["enforceUniquePath"].as_bool() != Some(true)
        {
            return Err(AddProjectError::InvalidBody);
        }
        let alias = raw["alias"].as_str().ok_or(AddProjectError::InvalidBody)?;
        if alias != trim(alias) || raw["originalAlias"].as_str() != Some(alias) {
            return Err(AddProjectError::InvalidBody);
        }
        let path = raw["path"].as_str().ok_or(AddProjectError::InvalidBody)?;
        let sources = raw["sourcePaths"]
            .as_array()
            .ok_or(AddProjectError::InvalidBody)?;
        let [only_source] = sources.as_slice() else {
            return Err(AddProjectError::InvalidBody);
        };
        if path.is_empty() || path.len() > MAX_FOLDER_BYTES || only_source.as_str() != Some(path) {
            return Err(AddProjectError::InvalidBody);
        }
        Ok(Self {
            alias: alias.to_owned(),
            raw_path: path.to_owned(),
        })
    }
}

/// Separate from any generic/Edit/Repair picker ticket. Correlation only;
/// neither the constructor nor session digest is derived from request JSON.
#[derive(Clone, Copy)]
pub struct AddPickerTicket(PickerTicket);

impl AddPickerTicket {
    pub fn serial(self) -> u64 {
        self.0.serial()
    }
}

/// Private Add-only approval lane. Begin/complete/revoke are owner-side hooks,
/// never raw request callbacks. The future caller must already have proven an
/// Add context and a current authenticated session and private picker reply.
pub struct AddProjectApproval(FolderApproval);

impl AddProjectApproval {
    pub fn new(listener_generation: [u8; 16]) -> Self {
        Self(FolderApproval::new(listener_generation))
    }

    pub fn begin_add(
        &mut self,
        owner: VerifiedDashboardSession,
        now: Instant,
    ) -> Result<AddPickerTicket, FolderApprovalError> {
        self.0.begin(owner, now).map(AddPickerTicket)
    }

    pub fn complete_from_private_picker(
        &mut self,
        ticket: AddPickerTicket,
        owner: VerifiedDashboardSession,
        result: NativeFolderResult<'_>,
        now: Instant,
    ) -> Result<Option<&str>, FolderApprovalError> {
        self.0.complete_from_native(ticket.0, owner, result, now)
    }

    pub(super) fn has_unspent_choice(&mut self, now: Instant) -> bool {
        self.0.has_unspent_choice(now)
    }

    pub fn revoke(&mut self) {
        self.0.revoke();
    }

    /// Pure planning over an already supplied normalized metadata snapshot.
    /// No project, config, or current-directory I/O. A matching selection is
    /// consumed before collision/commit planning even if the plan then fails.
    /// Successful output is insert-only metadata and not a config write or
    /// grant. A future transaction still needs current-state revalidation.
    pub fn plan(
        &mut self,
        intent: AddProjectIntent,
        owner: VerifiedDashboardSession,
        configured: &[DashboardWorkspaceMetadata],
        cwd: &Path,
        now: Instant,
    ) -> Result<AddProjectPatch, AddProjectError> {
        let AddProjectIntent { alias, raw_path } = intent;
        let selection = self
            .0
            .consume_for_create(owner, &raw_path, &[&raw_path], now)
            .map_err(|_| AddProjectError::NoCurrentChoice)?;
        let path = selection.into_selected_path();
        if !cwd.is_absolute() {
            return Err(AddProjectError::InvalidSnapshot);
        }
        if inherited_alias(&alias) || configured.iter().any(|workspace| workspace.alias == alias) {
            return Err(AddProjectError::AliasConflict);
        }
        let key = source_key(&path, cwd);
        for workspace in configured {
            if std::iter::once(&workspace.path)
                .chain(&workspace.source_paths)
                .map(|source| trim(source))
                .filter(|source| !source.is_empty())
                .any(|source| source_key(source, cwd) == key)
            {
                return Err(AddProjectError::SourceConflict);
            }
        }
        Ok(AddProjectPatch(DashboardWorkspaceMetadata {
            alias,
            path: path.clone(),
            source_paths: vec![path],
        }))
    }
}

/// One newly proposed workspace row only. No update, rename, remove, merge,
/// capability expansion or addressable commit API is carried by the patch.
pub struct AddProjectPatch(DashboardWorkspaceMetadata);

impl AddProjectPatch {
    pub fn into_metadata(self) -> DashboardWorkspaceMetadata {
        self.0
    }
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn source_key(path: &str, cwd: &Path) -> String {
    // Same lexical comparison as released Linux config editing. This is not
    // the membership check, and says nothing about symlinks or identity.
    lexical_absolute(&cwd.join(path))
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_owned()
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
