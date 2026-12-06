//! One-use create metadata approval from a trusted native folder chooser.
//!
//! Integration requirements: the Dashboard authenticates its session first;
//! the private launcher bridge opens a visible, active, local single-folder
//! chooser, not a renderer request with a path. Only that chooser completion
//! can call `complete_from_native`, and loss of the window/bridge calls `revoke`.
//! This state opens no directories, serializes no cookie or path authority,
//! and does not prove physical directory identity or grant any MCP operation.

use std::{
    fmt,
    path::Path,
    time::{Duration, Instant},
};

const PICK_WAIT: Duration = Duration::from_secs(120);
const CREATE_LIFETIME: Duration = Duration::from_secs(45);
const MAX_PATH_BYTES: usize = 4096;

/// The service constructs this from an already authenticated cookie digest.
/// It is not a substitute for authenticating the HTTP request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VerifiedDashboardSession([u8; 32]);

impl VerifiedDashboardSession {
    pub fn from_verified_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }
}

/// Correlation only. The private bridge retains this ticket on the service
/// side and sends only its serial over this instance's owned channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PickerTicket {
    listener_generation: [u8; 16],
    serial: u64,
}

impl PickerTicket {
    pub fn serial(self) -> u64 {
        self.serial
    }
}

pub enum NativeFolderResult<'a> {
    Accepted(&'a Path),
    Cancelled,
}

/// Passed once to the already validated create transaction. Do not put this
/// type on the wire or turn it into general file, shell or session access.
pub struct ConsumedFolderChoice(String);

impl ConsumedFolderChoice {
    pub fn into_selected_path(self) -> String {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderApprovalError {
    PickerBusy,
    Stale,
    InvalidNativeSelection,
    UnapprovedCreate,
}

impl fmt::Display for FolderApprovalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PickerBusy => "A folder chooser is already open.",
            Self::Stale => "The folder choice is no longer current. Choose the folder again.",
            Self::InvalidNativeSelection => "Choose one supported local folder.",
            Self::UnapprovedCreate => "Choose the exact project folder in Rel.AI before saving.",
        })
    }
}

impl std::error::Error for FolderApprovalError {}

pub struct FolderApproval {
    // A fresh trusted nonce per owned service listener, not a query parameter
    // or a window title. Two listener lifetimes do not share tickets.
    listener_generation: [u8; 16],
    next_serial: u64,
    slot: Slot,
}

enum Slot {
    Empty,
    Waiting {
        ticket: PickerTicket,
        session: VerifiedDashboardSession,
        since: Instant,
    },
    Selected {
        session: VerifiedDashboardSession,
        path: String,
        since: Instant,
    },
}

impl FolderApproval {
    /// The caller supplies a fresh per-listener random generation from the
    /// private startup path, independent of every capability or cookie.
    pub fn new(listener_generation: [u8; 16]) -> Self {
        Self {
            listener_generation,
            next_serial: 0,
            slot: Slot::Empty,
        }
    }

    pub fn begin(
        &mut self,
        session: VerifiedDashboardSession,
        now: Instant,
    ) -> Result<PickerTicket, FolderApprovalError> {
        self.expire(now);
        if matches!(self.slot, Slot::Waiting { .. }) {
            return Err(FolderApprovalError::PickerBusy);
        }
        let Some(serial) = self.next_serial.checked_add(1) else {
            self.revoke();
            return Err(FolderApprovalError::Stale);
        };
        self.next_serial = serial;
        let ticket = PickerTicket {
            listener_generation: self.listener_generation,
            serial,
        };
        // A new chooser invalidates any prior unspent selection immediately.
        self.slot = Slot::Waiting {
            ticket,
            session,
            since: now,
        };
        Ok(ticket)
    }

    /// Only the verified parent-owned native bridge invokes this. It must have
    /// already checked the active view and response correlation, and the caller
    /// must pass the still-current authenticated session, not decoded JSON.
    pub fn complete_from_native(
        &mut self,
        ticket: PickerTicket,
        current_session: VerifiedDashboardSession,
        outcome: NativeFolderResult<'_>,
        now: Instant,
    ) -> Result<Option<&str>, FolderApprovalError> {
        self.expire(now);
        let Slot::Waiting {
            ticket: expected,
            session,
            ..
        } = self.slot
        else {
            return Err(FolderApprovalError::Stale);
        };
        if expected != ticket || session != current_session {
            return Err(FolderApprovalError::Stale);
        }
        // Exactly one native completion, even if invalid or canceled.
        self.revoke();
        let NativeFolderResult::Accepted(path) = outcome else {
            return Ok(None);
        };
        let path =
            exactly_representable(path).ok_or(FolderApprovalError::InvalidNativeSelection)?;
        self.slot = Slot::Selected {
            session,
            path: path.to_owned(),
            since: now,
        };
        let Slot::Selected { path, .. } = &self.slot else {
            unreachable!()
        };
        // Only the same authenticated Dashboard's picker response needs the
        // display path. No ticket, session digest or extra file data is exposed.
        Ok(Some(path))
    }

    /// Consumes approval before the create transaction begins, including when
    /// persistence later fails. The caller only invokes this for an already
    /// validated `create` modal request, before any config or event change.
    pub fn consume_for_create(
        &mut self,
        session: VerifiedDashboardSession,
        primary_path: &str,
        source_paths: &[&str],
        now: Instant,
    ) -> Result<ConsumedFolderChoice, FolderApprovalError> {
        self.expire(now);
        let Slot::Selected {
            session: owner,
            path,
            ..
        } = &self.slot
        else {
            return Err(FolderApprovalError::UnapprovedCreate);
        };
        // The modal sends both fields. Exact spelling matters: no canonical
        // equivalence, replacement paths, missing list or extra sources.
        if *owner != session || primary_path != path || source_paths != [path.as_str()] {
            return Err(FolderApprovalError::UnapprovedCreate);
        }
        let Slot::Selected { path, .. } = std::mem::replace(&mut self.slot, Slot::Empty) else {
            unreachable!()
        };
        Ok(ConsumedFolderChoice(path))
    }

    pub(super) fn has_unspent_choice(&mut self, now: Instant) -> bool {
        self.expire(now);
        matches!(self.slot, Slot::Selected { .. })
    }

    /// Called by the trusted launcher lifecycle when the active view/document,
    /// native transport, or the authenticated session is no longer current.
    pub fn revoke(&mut self) {
        self.slot = Slot::Empty;
    }

    fn expire(&mut self, now: Instant) {
        let (since, lifetime) = match &self.slot {
            Slot::Empty => return,
            Slot::Waiting { since, .. } => (*since, PICK_WAIT),
            Slot::Selected { since, .. } => (*since, CREATE_LIFETIME),
        };
        if now
            .checked_duration_since(since)
            .is_none_or(|age| age >= lifetime)
        {
            self.revoke();
        }
    }
}

/// A GTK-selected path must survive the released renderer's string trimming
/// without changing spelling. Paths needing reinterpretation (including
/// trailing separators, POSIX backslash segments, dot segments, non-UTF8 or
/// remote URIs) aren't supported by this narrow Linux create flow. The config
/// editor still independently applies its normal protected-root checks.
fn exactly_representable(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let rest = text.strip_prefix('/')?;
    if text.len() > MAX_PATH_BYTES
        || text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}') != text
        || text.contains('\\')
        || text.chars().any(char::is_control)
        || rest
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICKED: &str = "/owned/example project";
    const OTHER: &str = "/owned/unselected";

    fn session(id: u8) -> VerifiedDashboardSession {
        VerifiedDashboardSession::from_verified_digest([id; 32])
    }

    fn choose(state: &mut FolderApproval, owner: VerifiedDashboardSession, now: Instant) {
        let ticket = state.begin(owner, now).unwrap();
        assert_ne!(ticket.serial(), 0);
        assert_eq!(
            state
                .complete_from_native(
                    ticket,
                    owner,
                    NativeFolderResult::Accepted(Path::new(PICKED)),
                    now
                )
                .unwrap(),
            Some(PICKED)
        );
    }

    fn cannot_use(state: &mut FolderApproval, owner: VerifiedDashboardSession, now: Instant) {
        assert!(matches!(
            state.consume_for_create(owner, PICKED, &[PICKED], now),
            Err(FolderApprovalError::UnapprovedCreate)
        ));
    }

    #[test]
    fn http_spelling_is_not_authority_and_exact_native_selection_is_one_use() {
        let now = Instant::now();
        let owner = session(17);
        let mut not_selected = FolderApproval::new([1; 16]);
        cannot_use(&mut not_selected, owner, now);
        choose(&mut not_selected, owner, now);
        for (primary, sources) in [
            (OTHER, &[OTHER][..]),
            (PICKED, &[PICKED, OTHER][..]),
            (PICKED, &[PICKED, PICKED][..]),
            (PICKED, &[][..]),
            (PICKED, &["/owned//example project"][..]),
            ("/owned/./example project", &[PICKED][..]),
        ] {
            assert!(matches!(
                not_selected.consume_for_create(owner, primary, sources, now),
                Err(FolderApprovalError::UnapprovedCreate)
            ));
        }
        cannot_use(&mut not_selected, session(18), now);
        let consumed = not_selected
            .consume_for_create(owner, PICKED, &[PICKED], now)
            .unwrap();
        assert_eq!(consumed.into_selected_path(), PICKED);
        // Even a failed downstream config write cannot replay a spent choice.
        cannot_use(&mut not_selected, owner, now);
    }

    #[test]
    fn pending_native_callback_must_match_request_owner_and_listener() {
        let now = Instant::now();
        let owner = session(11);
        let mut old = FolderApproval::new([1; 16]);
        let old_ticket = old.begin(owner, now).unwrap();
        let mut restarted = FolderApproval::new([2; 16]);
        let first = restarted.begin(owner, now).unwrap();
        assert_eq!(old_ticket.serial(), first.serial());
        assert_eq!(
            restarted.begin(owner, now),
            Err(FolderApprovalError::PickerBusy)
        );
        assert_eq!(
            restarted.complete_from_native(
                old_ticket,
                owner,
                NativeFolderResult::Accepted(Path::new(PICKED)),
                now
            ),
            Err(FolderApprovalError::Stale)
        );
        assert_eq!(
            restarted.complete_from_native(
                first,
                session(12),
                NativeFolderResult::Accepted(Path::new(PICKED)),
                now
            ),
            Err(FolderApprovalError::Stale)
        );
        cannot_use(&mut restarted, owner, now);
        assert_eq!(
            restarted.complete_from_native(first, owner, NativeFolderResult::Cancelled, now),
            Ok(None)
        );
        assert_eq!(
            restarted.complete_from_native(
                first,
                owner,
                NativeFolderResult::Accepted(Path::new(PICKED)),
                now
            ),
            Err(FolderApprovalError::Stale)
        );
        cannot_use(&mut restarted, owner, now);
    }

    #[test]
    fn expiry_is_monotonic_and_clears_late_picker_and_unspent_consent() {
        let now = Instant::now();
        let owner = session(21);
        let mut state = FolderApproval::new([1; 16]);
        let issued = state.begin(owner, now).unwrap();
        assert_eq!(
            state.complete_from_native(
                issued,
                owner,
                NativeFolderResult::Accepted(Path::new(PICKED)),
                now + PICK_WAIT
            ),
            Err(FolderApprovalError::Stale)
        );
        let renewed = state.begin(owner, now + PICK_WAIT).unwrap();
        assert_ne!(renewed.serial(), issued.serial());
        let selected = now + PICK_WAIT + Duration::from_secs(1);
        assert_eq!(
            state.complete_from_native(
                renewed,
                owner,
                NativeFolderResult::Accepted(Path::new(PICKED)),
                selected
            ),
            Ok(Some(PICKED))
        );
        cannot_use(&mut state, owner, selected + CREATE_LIFETIME);
        choose(&mut state, owner, selected + CREATE_LIFETIME);
        cannot_use(&mut state, owner, selected); // Invalid reverse clock closes the slot.
    }

    #[test]
    fn another_picker_or_active_window_loss_revokes_the_prior_choice() {
        let now = Instant::now();
        let owner = session(20);
        let mut state = FolderApproval::new([1; 16]);
        choose(&mut state, owner, now);
        let second = state.begin(owner, now).unwrap();
        cannot_use(&mut state, owner, now);
        state.revoke();
        assert_eq!(
            state.complete_from_native(
                second,
                owner,
                NativeFolderResult::Accepted(Path::new(PICKED)),
                now
            ),
            Err(FolderApprovalError::Stale)
        );
        choose(&mut state, owner, now);
        state.revoke();
        cannot_use(&mut state, owner, now);
    }

    #[test]
    fn unsupported_native_spelling_does_not_issue_approval() {
        let now = Instant::now();
        let owner = session(31);
        let mut state = FolderApproval::new([1; 16]);
        let oversized = format!("/{}", "a".repeat(MAX_PATH_BYTES));
        for path in [
            "file:///owned/sample",
            "relative",
            "/",
            "/owned/../sample",
            "/owned//sample",
            "/owned/example project ",
            "/owned/example project/",
            "/owned/c\\d",
            "/owned/control\n",
            oversized.as_str(),
        ] {
            let ticket = state.begin(owner, now).unwrap();
            assert_eq!(
                state.complete_from_native(
                    ticket,
                    owner,
                    NativeFolderResult::Accepted(Path::new(path)),
                    now
                ),
                Err(FolderApprovalError::InvalidNativeSelection)
            );
            assert_eq!(
                state.complete_from_native(
                    ticket,
                    owner,
                    NativeFolderResult::Accepted(Path::new(PICKED)),
                    now
                ),
                Err(FolderApprovalError::Stale)
            );
            cannot_use(&mut state, owner, now);
        }
        #[cfg(unix)]
        {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            let invalid = Path::new(OsStr::from_bytes(b"/owned/\xff"));
            let ticket = state.begin(owner, now).unwrap();
            assert_eq!(
                state.complete_from_native(
                    ticket,
                    owner,
                    NativeFolderResult::Accepted(invalid),
                    now
                ),
                Err(FolderApprovalError::InvalidNativeSelection)
            );
        }
    }
}
