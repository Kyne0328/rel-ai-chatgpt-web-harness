//! Unregistered proof-only adapter for one marked current-v7 config copy.
//! Not a production config locator, writer, HTTP handler, or project access.

use super::{
    folder_add_intent::{AddProjectApproval, AddProjectError, AddProjectIntent, AddProjectPatch},
    folder_approval::VerifiedDashboardSession,
};
use relai_rust::normal_config::{
    ConfigLocation,
    dashboard_workspace::{
        ApprovedWorkspaceSources, DashboardWorkspaceMetadata, DashboardWorkspaceUpsert,
        WorkspaceUpsertErrorKind,
    },
};
use serde_json::{Value, json};
use std::{
    env,
    ffi::{CStr, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
    time::Instant,
};

pub const COPY: &str = "workspace-copy.json";
pub const MARKER: &str = ".owned-add-copy-proof";
pub const MARKER_BYTES: &[u8] = b"private relai inert v7 add config copy proof\n";
const MAX_COPY_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyCommitError {
    NotOwnedCopy,
    Add(AddProjectError),
    InvalidPlan,
    AlreadyCommitted,
    Conflict,
    Busy,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyCommitReceipt {
    /// Local synthetic receipt only, not a persisted or Dashboard revision.
    pub revision: u8,
}

pub struct OwnedAddCopy {
    location: ConfigLocation,
    scope: PathBuf,
    directory: File,
    state: CommitState,
}

enum CommitState {
    Ready,
    Confirmed,
    Unconfirmed,
}

impl OwnedAddCopy {
    /// Valid only in this fixture's freshly owned process/cwd. Requiring an
    /// exact explicit selection means ConfigLocation never takes its default.
    pub fn admit_child() -> Result<Self, CopyCommitError> {
        let scope = env::current_dir().map_err(|_| CopyCommitError::NotOwnedCopy)?;
        // SAFETY: these Linux identity accessors take no inputs or pointers.
        let parent = unsafe { libc::getppid() };
        let scope_prefix = format!("relai-owned-add-copy-{parent}-");
        if !scope.is_absolute()
            || !scope
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.starts_with(&scope_prefix))
            || env::var_os("HOME").as_deref() != Some(scope.as_os_str())
            || env::var_os("REL_AI_MCP_CONFIG").as_deref() != Some(scope.join(COPY).as_os_str())
            || env::var_os("REL_AI_MCP_STATE_DIR").is_some()
        {
            return Err(CopyCommitError::NotOwnedCopy);
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&scope)
            .map_err(|_| CopyCommitError::NotOwnedCopy)?;
        let location = ConfigLocation::from_process().map_err(|_| CopyCommitError::NotOwnedCopy)?;
        if location.config_path() != scope.join(COPY) {
            return Err(CopyCommitError::NotOwnedCopy);
        }
        let copy = Self {
            location,
            scope,
            directory,
            state: CommitState::Ready,
        };
        copy.check_marker()?;
        Ok(copy)
    }

    pub fn revision(&self) -> u8 {
        u8::from(matches!(self.state, CommitState::Confirmed))
    }

    /// Consume current private approval and retain no detached patch outside
    /// this synchronous call. Only the real config transaction writes.
    pub fn commit(
        &mut self,
        approval: &mut AddProjectApproval,
        intent: AddProjectIntent,
        owner: VerifiedDashboardSession,
        earlier_snapshot: &[DashboardWorkspaceMetadata],
    ) -> Result<CopyCommitReceipt, CopyCommitError> {
        match self.state {
            CommitState::Confirmed => return Err(CopyCommitError::AlreadyCommitted),
            CommitState::Unconfirmed => return Err(CopyCommitError::Unconfirmed),
            CommitState::Ready => (),
        }
        let plan = approval
            .plan(intent, owner, earlier_snapshot, &self.scope, Instant::now())
            .map_err(CopyCommitError::Add)?;
        self.commit_plan(plan)
    }

    fn commit_plan(&mut self, plan: AddProjectPatch) -> Result<CopyCommitReceipt, CopyCommitError> {
        self.check_current_copy()?;
        let metadata = plan.into_metadata();
        if metadata.source_paths != [metadata.path.as_str()] {
            return Err(CopyCommitError::InvalidPlan);
        }
        let released = json!({"action":"upsert", "mode":"create", "alias":metadata.alias,
            "originalAlias":metadata.alias, "path":metadata.path,
            "sourcePaths":metadata.source_paths, "enforceUniquePath":true});
        let bytes = serde_json::to_vec(&released).map_err(|_| CopyCommitError::InvalidPlan)?;
        let request =
            DashboardWorkspaceUpsert::parse(&bytes).map_err(|_| CopyCommitError::InvalidPlan)?;
        // This value came from the consumed picker approval, never an
        // incoming request field or an arbitrary caller-supplied allowlist.
        let approved = ApprovedWorkspaceSources::from_owner_selection([metadata.path.clone()])
            .map_err(|_| CopyCommitError::InvalidPlan)?;
        let saved = self
            .location
            .dashboard_workspace_upsert(&request, &approved)
            .map_err(|error| match error.kind {
                WorkspaceUpsertErrorKind::Conflict => CopyCommitError::Conflict,
                WorkspaceUpsertErrorKind::Busy => CopyCommitError::Busy,
                WorkspaceUpsertErrorKind::Invalid | WorkspaceUpsertErrorKind::Scope => {
                    CopyCommitError::InvalidPlan
                }
                WorkspaceUpsertErrorKind::Storage => {
                    self.state = CommitState::Unconfirmed;
                    CopyCommitError::Unconfirmed
                }
            })?;
        let saved = saved.workspace();
        if saved.alias != metadata.alias
            || saved.path != metadata.path
            || saved.source_paths != metadata.source_paths
        {
            self.state = CommitState::Unconfirmed;
            return Err(CopyCommitError::Unconfirmed);
        }
        self.state = CommitState::Confirmed;
        Ok(CopyCommitReceipt {
            revision: self.revision(),
        })
    }

    fn check_marker(&self) -> Result<(), CopyCommitError> {
        let observed =
            fs::symlink_metadata(&self.scope).map_err(|_| CopyCommitError::NotOwnedCopy)?;
        let retained = self
            .directory
            .metadata()
            .map_err(|_| CopyCommitError::NotOwnedCopy)?;
        // SAFETY: geteuid has no inputs or pointers.
        let user = unsafe { libc::geteuid() };
        if !observed.is_dir()
            || observed.uid() != user
            || observed.mode() & 0o777 != 0o700
            || (observed.dev(), observed.ino()) != (retained.dev(), retained.ino())
        {
            return Err(CopyCommitError::NotOwnedCopy);
        }
        let marker = read_bounded(
            &self.directory,
            c".owned-add-copy-proof",
            MARKER_BYTES.len() as u64,
            user,
        )
        .map_err(|_| CopyCommitError::NotOwnedCopy)?;
        if marker != MARKER_BYTES {
            return Err(CopyCommitError::NotOwnedCopy);
        }
        Ok(())
    }

    fn check_current_copy(&self) -> Result<(), CopyCommitError> {
        self.check_marker()?;
        // SAFETY: geteuid has no inputs or pointers.
        let user = unsafe { libc::geteuid() };
        let copy = read_bounded(
            &self.directory,
            c"workspace-copy.json",
            MAX_COPY_BYTES,
            user,
        )
        .map_err(|_| CopyCommitError::NotOwnedCopy)?;
        let value: Value =
            serde_json::from_slice(&copy).map_err(|_| CopyCommitError::NotOwnedCopy)?;
        if value["version"].as_u64() != Some(7) || !value["workspaces"].is_object() {
            return Err(CopyCommitError::NotOwnedCopy);
        }
        Ok(())
    }
}

fn read_bounded(directory: &File, leaf: &CStr, max: u64, owner: u32) -> io::Result<Vec<u8>> {
    // SAFETY: a retained private directory and one fixed NUL-terminated
    // leaf. No symlink traversal, named pipe block, or create action.
    let raw = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this successful openat returned a newly owned descriptor.
    let file = unsafe { File::from_raw_fd(raw) };
    let info = file.metadata()?;
    if !info.is_file()
        || info.uid() != owner
        || info.nlink() != 1
        || info.mode() & 0o022 != 0
        || info.len() > max
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}
