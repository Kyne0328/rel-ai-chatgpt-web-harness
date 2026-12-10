//! Present an already observed ordinary read-only Exec result. This code
//! does not attest observations or make any decision to launch, signal,
//! retry or allow a command. An unknown exit code is not a successful exit.

const EXECUTED: u32 = 1;
const TIMED_OUT: u32 = 2;
const CANCELLED: u32 = 4;
const QUEUE_TIMED_OUT: u32 = 8;
const SUCCEEDED: u32 = 16;
const INPUT_MASK: u32 = EXECUTED | TIMED_OUT | CANCELLED | QUEUE_TIMED_OUT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub executed: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub queue_timed_out: bool,
    pub command_succeeded: bool,
}

impl Receipt {
    pub const fn word(self) -> u32 {
        (self.executed as u32) * EXECUTED
            | (self.timed_out as u32) * TIMED_OUT
            | (self.cancelled as u32) * CANCELLED
            | (self.queue_timed_out as u32) * QUEUE_TIMED_OUT
            | (self.command_succeeded as u32) * SUCCEEDED
    }
}

/// Bit layout is fixed; absent/non-numeric exit observations use NaN.
/// Keep physical timeout precedence separate from a later accounting expiry.
pub fn project(exit_code: f64, observed: u32) -> Option<Receipt> {
    if observed & !INPUT_MASK != 0 {
        return None;
    }
    let timed_out = observed & TIMED_OUT != 0;
    let cancelled = observed & CANCELLED != 0 && !timed_out;
    Some(Receipt {
        executed: observed & EXECUTED != 0,
        timed_out,
        cancelled,
        queue_timed_out: observed & QUEUE_TIMED_OUT != 0,
        command_succeeded: exit_code == 0.0 && !timed_out && !cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_exit_and_interruption_precedence_and_plain_observation_bits() {
        for bits in 0..=INPUT_MASK {
            let timeout = bits & TIMED_OUT != 0;
            let cancelled = bits & CANCELLED != 0 && !timeout;
            for exit in [0.0, -0.0, 1.0, -1.0, f64::NAN] {
                let projected = project(exit, bits).unwrap();
                assert_eq!(projected.executed, bits & EXECUTED != 0);
                assert_eq!(projected.queue_timed_out, bits & QUEUE_TIMED_OUT != 0);
                assert_eq!(projected.timed_out, timeout);
                assert_eq!(projected.cancelled, cancelled);
                assert_eq!(
                    projected.command_succeeded,
                    exit == 0.0 && !timeout && !cancelled
                );
            }
        }
        assert!(project(0.0, SUCCEEDED).is_none());
    }
}
