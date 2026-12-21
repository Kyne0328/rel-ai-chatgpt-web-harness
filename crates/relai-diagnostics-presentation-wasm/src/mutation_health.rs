//! Private one-shot workspace-health frame. Only the package's owner selects
//! a scope. No text, path, file handle, worker identifier, or public flag is
//! accepted; this ABI never grants recovery or mutation authority.
use super::REFUSED;
use relai_diagnostics_presentation::mutation_health::{
    MutationObservation, ObservationScope, receive,
};

#[derive(Default)]
pub(super) struct Turn {
    last: i32,
    active: Option<(i32, ObservationScope)>,
}

impl Turn {
    pub(super) fn begin(&mut self, scope: u32) -> i32 {
        if self.active.is_some() {
            return REFUSED;
        }
        let scope = match scope {
            0 => ObservationScope::Independent,
            1 => ObservationScope::CurrentService,
            _ => return REFUSED,
        };
        let Some(ticket) = self.last.checked_add(1) else {
            return REFUSED;
        };
        self.last = ticket;
        self.active = Some((ticket, scope));
        ticket
    }

    pub(super) fn reset(&mut self) {
        self.active = None;
    }

    pub(super) fn receive(
        &mut self,
        ticket: i32,
        kind: u32,
        count: u32,
        flags: u32,
        has_time: u32,
        epoch_ms: f64,
    ) -> i32 {
        // Clear on success, refusal, or a stale ticket. No exporter can
        // recover an old live scope by reordering or replaying a frame.
        let Some((expected, scope)) = self.active.take() else {
            return REFUSED;
        };
        if ticket != expected {
            return REFUSED;
        }
        let blocked_at = match has_time {
            0 if epoch_ms.to_bits() == 0 => None,
            1 if epoch_ms.is_finite()
                && epoch_ms.fract() == 0.0
                && epoch_ms.abs() <= 8_640_000_000_000_000.0 =>
            {
                Some(epoch_ms as i64)
            }
            _ => return REFUSED,
        };
        let empty = count == 0 && flags == 0 && blocked_at.is_none();
        let observation = match kind {
            0 if empty => MutationObservation::Clear,
            1 if count == 0 && flags == 0 => {
                let Some(blocked_at) = blocked_at else {
                    return REFUSED;
                };
                MutationObservation::QueueBlocked { blocked_at }
            }
            2 if empty => MutationObservation::InvalidCheckpoint,
            3 => {
                let Ok(flags) = u8::try_from(flags) else {
                    return REFUSED;
                };
                MutationObservation::Pending {
                    count,
                    flags,
                    blocked_at,
                }
            }
            4 if empty => MutationObservation::Unavailable,
            _ => return REFUSED,
        };
        match receive(scope, observation) {
            Ok(None) => 0,
            Ok(Some(report)) => match report.code {
                "WORKSPACE_MUTATION_BLOCKED" => 1,
                "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID" if kind == 2 => 2,
                "WORKSPACE_MUTATION_RECOVERY_INCOMPLETE" => 3,
                "WORKSPACE_MUTATION_RECOVERY_STATE_INVALID" => 4,
                "WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN" => 5,
                "WORKSPACE_MUTATION_TERMINATION_UNCERTAIN" => 6,
                "WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE" => 7,
                _ => REFUSED,
            },
            Err(_) => REFUSED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_turn_cannot_be_rebound_or_reused() {
        let mut health = Turn::default();
        assert_eq!(health.receive(1, 0, 0, 0, 0, 0.0), REFUSED);
        let live = health.begin(1);
        assert!(live > 0);
        assert_eq!(health.begin(0), REFUSED);
        assert_eq!(health.receive(live, 1, 0, 0, 1, 0.0), 1);
        assert_eq!(health.receive(live, 0, 0, 0, 0, 0.0), REFUSED);
        let cold = health.begin(0);
        assert!(cold > live);
        assert_eq!(health.receive(cold, 1, 0, 0, 1, 0.0), REFUSED);
        let next = health.begin(1);
        assert_eq!(health.receive(live, 0, 0, 0, 0, 0.0), REFUSED);
        assert_eq!(health.receive(next, 0, 0, 0, 0, 0.0), REFUSED);
        let closing = health.begin(1);
        health.reset();
        assert_eq!(health.receive(closing, 0, 0, 0, 0, 0.0), REFUSED);
        assert!(health.begin(0) > closing);
    }

    #[test]
    fn malformed_and_unavailable_are_distinct_from_clear() {
        let mut health = Turn::default();
        assert_eq!(health.begin(2), REFUSED);
        for (kind, count, flags, presence, stamp) in [
            (9, 0, 0, 0, 0.0),
            (0, 1, 0, 0, 0.0),
            (0, 0, 0, 0, -0.0),
            (0, 0, 0, 1, 0.0),
            (3, 1, 8, 0, 0.0),
            (3, 1, 256, 0, 0.0),
            (3, 3_001, 0, 0, 0.0),
            (3, 1, 0, 2, 0.0),
            (3, 1, 0, 1, f64::NAN),
            (3, 1, 0, 1, 0.5),
            (3, 1, 0, 1, 8_640_000_000_000_001.0),
        ] {
            let ticket = health.begin(0);
            assert!(ticket > 0);
            assert_eq!(
                health.receive(ticket, kind, count, flags, presence, stamp),
                REFUSED
            );
        }
        for (kind, count, flags, outcome) in [
            (0, 0, 0, 0),
            (2, 0, 0, 2),
            (3, 1, 7, 3),
            (3, 1, 6, 4),
            (3, 1, 4, 5),
            (3, 1, 0, 6),
            (4, 0, 0, 7),
        ] {
            let ticket = health.begin(0);
            assert_eq!(health.receive(ticket, kind, count, flags, 0, 0.0), outcome);
        }
    }
}
