//! Read-only npm workspace mutation health from one synchronous owner observation.
//! The owner does every filesystem and live-set check. These facts are not a
//! grant and may never be supplied by a command-line option or an HTTP body.
//! In particular, an independent observer cannot borrow a service quarantine
//! or exempt any record as locally live. It supplies the cold inventory.

pub const PENDING_INCOMPLETE: u8 = 1;
pub const PENDING_INVALID: u8 = 2;
pub const PENDING_LEGACY_UNBOUND: u8 = 4;
const ALL_FLAGS: u8 = PENDING_INCOMPLETE | PENDING_INVALID | PENDING_LEGACY_UNBOUND;
// Two current authority directories (canonical + physical), plus the
// separately bounded legacy inventory. The JS observer limits each to 1,000.
const MAX_PENDING: u32 = 3_000;
const MAX_TIME_CLIP: i64 = 8_640_000_000_000_000;
const UNCERTAIN: &str = "A previous mutating process may still be running. Project changes are blocked until its termination is confirmed and safe recovery is completed.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationScope {
    Independent,
    CurrentService,
}

#[derive(Clone, Copy, Debug)]
pub enum MutationObservation {
    Clear,
    QueueBlocked {
        blocked_at: i64,
    },
    InvalidCheckpoint,
    Pending {
        count: u32,
        flags: u8,
        blocked_at: Option<i64>,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub code: &'static str,
    pub blocked_at: Option<i64>,
    pub message: &'static str,
    // Only persistent recovery rows include recoveryRequired/source. Both
    // shapes have blocked:true and terminationCertainty:"unknown".
    pub persistent_recovery: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidMutationObservation;

pub fn receive(
    scope: ObservationScope,
    observation: MutationObservation,
) -> Result<Option<Report>, InvalidMutationObservation> {
    use MutationObservation::*;
    let recovery = |code, blocked_at, message| Report {
        code,
        blocked_at,
        message,
        persistent_recovery: true,
    };
    Ok(Some(match observation {
        Clear => return Ok(None),
        QueueBlocked { blocked_at } => {
            if scope != ObservationScope::CurrentService || !is_epoch_millis(blocked_at) {
                return Err(InvalidMutationObservation);
            }
            Report {
                code: "WORKSPACE_MUTATION_BLOCKED",
                blocked_at: Some(blocked_at),
                message: UNCERTAIN,
                persistent_recovery: false,
            }
        }
        InvalidCheckpoint => recovery(
            "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID",
            None,
            "Saved mutation recovery evidence is missing or changed; changes remain protected.",
        ),
        Unavailable => recovery(
            "WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE",
            None,
            "Process recovery state cannot be verified. Project changes require review before they can resume.",
        ),
        Pending {
            count,
            flags,
            blocked_at,
        } => {
            if !(1..=MAX_PENDING).contains(&count)
                || flags & !ALL_FLAGS != 0
                || blocked_at.is_some_and(|stamp| !is_epoch_millis(stamp))
            {
                return Err(InvalidMutationObservation);
            }
            if flags & PENDING_INCOMPLETE != 0 {
                recovery(
                    "WORKSPACE_MUTATION_RECOVERY_INCOMPLETE",
                    blocked_at,
                    "Process recovery inventory is incomplete. Project changes are blocked until the outstanding state is reviewed.",
                )
            } else if flags & PENDING_INVALID != 0 {
                recovery(
                    "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID",
                    blocked_at,
                    "Process recovery state is invalid or unreadable. Project changes are blocked until that state is reviewed.",
                )
            } else if flags & PENDING_LEGACY_UNBOUND != 0 {
                recovery(
                    "WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN",
                    blocked_at,
                    "Existing recovery records do not identify a verified project folder. Project changes are blocked until that state is reviewed.",
                )
            } else {
                recovery(
                    "WORKSPACE_MUTATION_TERMINATION_UNCERTAIN",
                    blocked_at,
                    UNCERTAIN,
                )
            }
        }
    }))
}

// ECMAScript TimeClip range; the ABI carries only a canonical scalar.
fn is_epoch_millis(value: i64) -> bool {
    (-MAX_TIME_CLIP..=MAX_TIME_CLIP).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: i64 = 946_684_800_000;

    #[test]
    fn independent_cannot_publish_queue_custody() {
        let queue = MutationObservation::QueueBlocked { blocked_at: STAMP };
        assert_eq!(
            receive(ObservationScope::Independent, queue),
            Err(InvalidMutationObservation),
        );
        let row = receive(ObservationScope::CurrentService, queue)
            .unwrap()
            .unwrap();
        assert_eq!(row.code, "WORKSPACE_MUTATION_BLOCKED");
        assert_eq!(row.blocked_at, Some(STAMP));
        assert!(!row.persistent_recovery);
    }

    #[test]
    fn pending_inventory_retains_precedence_in_either_scope() {
        for scope in [
            ObservationScope::Independent,
            ObservationScope::CurrentService,
        ] {
            for (flags, code) in [
                (ALL_FLAGS, "WORKSPACE_MUTATION_RECOVERY_INCOMPLETE"),
                (
                    PENDING_INVALID | PENDING_LEGACY_UNBOUND,
                    "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID",
                ),
                (
                    PENDING_LEGACY_UNBOUND,
                    "WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN",
                ),
                (0, "WORKSPACE_MUTATION_TERMINATION_UNCERTAIN"),
            ] {
                let row = receive(
                    scope,
                    MutationObservation::Pending {
                        count: 1,
                        flags,
                        blocked_at: Some(STAMP),
                    },
                )
                .unwrap()
                .unwrap();
                assert_eq!(row.code, code);
                assert_eq!(row.blocked_at, Some(STAMP));
                assert!(row.persistent_recovery);
            }
        }
    }

    #[test]
    fn missing_evidence_or_unchecked_values_do_not_become_healthy() {
        let scope = ObservationScope::Independent;
        assert_eq!(receive(scope, MutationObservation::Clear), Ok(None));
        let invalid = receive(scope, MutationObservation::InvalidCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(invalid.code, "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID");
        let unavailable = receive(scope, MutationObservation::Unavailable)
            .unwrap()
            .unwrap();
        assert_eq!(unavailable.code, "WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE");
        for (count, flags, blocked_at) in [
            (0, 0, None),
            (MAX_PENDING + 1, 0, None),
            (1, ALL_FLAGS + 1, None),
            (1, 0, Some(i64::MAX)),
            (1, 0, Some(-MAX_TIME_CLIP - 1)),
        ] {
            assert_eq!(
                receive(
                    scope,
                    MutationObservation::Pending {
                        count,
                        flags,
                        blocked_at
                    }
                ),
                Err(InvalidMutationObservation),
            );
        }
        assert!(is_epoch_millis(MAX_TIME_CLIP));
        assert!(is_epoch_millis(-MAX_TIME_CLIP));
    }
}
