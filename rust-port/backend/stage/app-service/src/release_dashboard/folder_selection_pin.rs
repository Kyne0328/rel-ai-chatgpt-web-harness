//! Detached Linux candidate for the existing Add Project chooser lane.
//! No HTTP, GTK, new workspace authorization or config writes are wired here.
//!
//! Pin only after the native lane accepts the exact session/ticket, not while
//! reading browser JSON. No reading repository files or listing directories.
use super::{
    folder_add_intent::{
        AddPickerTicket, AddProjectApproval, AddProjectError, AddProjectIntent, AddProjectPatch,
    },
    folder_approval::{FolderApprovalError, NativeFolderResult, VerifiedDashboardSession},
};
use relai_rust::normal_config::{
    dashboard_workspace::DashboardWorkspaceMetadata, picked_directory::PickedDirectory,
};
use std::{path::Path, time::Instant};

/// Both state machines are private. An invalid/foreign completion cannot
/// capture authority or replace a matching selection already in this lane.
pub(super) struct DirectoryPinnedAdd {
    approval: AddProjectApproval,
    pin: Option<(String, PickedDirectory)>,
}

impl DirectoryPinnedAdd {
    pub(super) fn new(generation: [u8; 16]) -> Self {
        Self {
            approval: AddProjectApproval::new(generation),
            pin: None,
        }
    }
    pub(super) fn begin_add(
        &mut self,
        owner: VerifiedDashboardSession,
        now: Instant,
    ) -> Result<AddPickerTicket, FolderApprovalError> {
        let ticket = self.approval.begin_add(owner, now)?;
        self.pin = None;
        Ok(ticket)
    }
    pub(super) fn complete_from_private_picker(
        &mut self,
        ticket: AddPickerTicket,
        owner: VerifiedDashboardSession,
        outcome: NativeFolderResult<'_>,
        now: Instant,
    ) -> Result<Option<String>, FolderApprovalError> {
        self.expire(now);
        let chosen = self
            .approval
            .complete_from_private_picker(ticket, owner, outcome, now)
            .map(|result| result.map(str::to_owned))?;
        let Some(path) = chosen else {
            self.pin = None;
            return Ok(None);
        };
        match PickedDirectory::capture(&path) {
            Ok(pin) => self.pin = Some((path.clone(),pin)),
            Err(_) => {
                self.revoke();
                return Err(FolderApprovalError::InvalidNativeSelection);
            }
        }
        Ok(Some(path))
    }
    /// Call from the owning service lifetime timer even when the Dashboard
    /// makes no further request, so expired selection descriptors close.
    pub(super) fn expire(&mut self, now: Instant) {
        if !self.approval.has_unspent_choice(now) {
            self.pin = None;
        }
    }

    pub(super) fn current_pinned_path(&mut self, now: Instant) -> Option<&str> {
        self.expire(now);
        self.pin.as_ref().map(|(path,_)|path.as_str())
    }

    pub(super) fn revoke(&mut self) {
        self.pin = None;
        self.approval.revoke();
    }

    /// Consume the exact form selection, transferring the directory guard
    /// into the config call. The guard is never returned to the renderer.
    pub(super) fn take_current(
        &mut self,
        intent: AddProjectIntent,
        owner: VerifiedDashboardSession,
        configured: &[DashboardWorkspaceMetadata],
        cwd: &Path,
        now: Instant,
    ) -> Result<(AddProjectPatch, PickedDirectory), AddProjectError> {
        self.expire(now);
        let decision = self.approval.plan(intent, owner, configured, cwd, now);
        match decision {
            Ok(patch) => self
                .pin
                .take()
                .map(|(_,pin)| (patch, pin))
                .ok_or(AddProjectError::NoCurrentChoice),
            Err(err) => {
                self.expire(now);
                Err(err)
            }
        }
    }
}
