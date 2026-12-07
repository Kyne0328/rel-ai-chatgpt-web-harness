//! Shared owner label, phase, and bounded record model.

// The owned-history fold and the read-only projection use the same record cap.
pub(crate) const MAX_SNAPSHOT_ROWS: usize = 4096;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Scope {
    pub owner_key: [u8; 32],
    pub workspace_key: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Starting,
    Running,
    Stopping,
    Orphaned,
    Stopped,
    Exited,
    Failed,
}

impl Phase {
    pub(crate) fn terminal(self) -> bool {
        matches!(self, Self::Stopped | Self::Exited | Self::Failed)
    }
}

#[derive(Clone, Copy)]
pub struct Record<'a> {
    pub scope: Scope,
    pub row: Row<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row<'a> {
    // A managed record ID, not a host PID, handle, command or authorization.
    pub id: &'a str,
    pub phase: Phase,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
}

// An opaque owner-supplied record label, never an OS PID or authority.
pub(crate) fn valid_record_id(id: &str) -> bool {
    id.strip_prefix("proc_").is_some_and(|opaque| {
        (20..=160).contains(&opaque.len())
            && opaque
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'_' | b'-'))
    })
}
