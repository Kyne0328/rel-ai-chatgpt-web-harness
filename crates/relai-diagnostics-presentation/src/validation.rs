//! Outcome of already-observed validation checks. This reducer receives no
//! command, process handle, path, output, task identifier, or workspace.
//! Plan selection, execution authority, snapshots and persistence stay with
//! the host. Failing a check does not discard other eligible check evidence.

const OK: u16 = 1;
const NOT_EXECUTED: u16 = 2;
const REUSED: u16 = 4;
const CANCELLED: u16 = 8;
const TIMED_OUT: u16 = 16;
const QUEUE_TIMED_OUT: u16 = 32;
const BLOCKED: u16 = 64;
const UNCONFIRMED: u16 = 128;
const KNOWN_ROW: u16 = 255;
const RETAIN: u16 = CANCELLED | TIMED_OUT | QUEUE_TIMED_OUT | UNCONFIRMED;

const INTERRUPTED: u32 = 1;
const DEADLINE: u32 = 2;
const STALE: u32 = 4;
const DURABLE: u32 = 8;
const KNOWN_CONTEXT: u32 = 15;

pub const OBSERVATION_WORDS: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Observations {
    count: u32,
    completed: u32,
    first_failure: u32,
    first_admission: u32,
    flags: u16,
}

impl Observations {
    /// One-based indices let the host bind the original opaque rows. An
    /// empty value has no observations; zero is never a selected index.
    pub fn from_words(
        [count, completed, first_failure, first_admission, flags]: [u32; OBSERVATION_WORDS],
    ) -> Option<Self> {
        let flags = u16::try_from(flags).ok()?;
        if [completed, first_failure, first_admission]
            .into_iter()
            .any(|n| n > count)
            || flags & !RETAIN != 0
            || (count == 0 && flags != 0)
        {
            return None;
        }
        Some(Self {
            count,
            completed,
            first_failure,
            first_admission,
            flags,
        })
    }

    pub fn words(self) -> [u32; OBSERVATION_WORDS] {
        [
            self.count,
            self.completed,
            self.first_failure,
            self.first_admission,
            u32::from(self.flags),
        ]
    }

    /// Resume on the next ordered chunk. Chunking must not cap the overall
    /// result or change which check failed/was blocked first.
    pub fn fold(mut self, rows: &[u16]) -> Option<Self> {
        self.count.checked_add(u32::try_from(rows.len()).ok()?)?;
        for &row in rows {
            if row & !KNOWN_ROW != 0 {
                return None;
            }
            self.count += 1;
            if row & CANCELLED == 0 && (row & NOT_EXECUTED == 0 || row & REUSED != 0) {
                self.completed += 1;
            }
            if self.first_failure == 0 && row & OK == 0 {
                self.first_failure = self.count;
            }
            if self.first_admission == 0
                && row & (BLOCKED | NOT_EXECUTED) == (BLOCKED | NOT_EXECUTED)
            {
                self.first_admission = self.count;
            }
            self.flags |= row & RETAIN;
        }
        Some(self)
    }

    /// The fingerprint comparison and deadline observation both come from
    /// the host. Choosing a result does not authorize new I/O or execution.
    pub fn outcome(self, total: u32, context: u32, executed: u32, reused: u32) -> Option<Outcome> {
        if context & !KNOWN_CONTEXT != 0 || total < self.count {
            return None;
        }
        let interrupted = context & INTERRUPTED != 0;
        let deadline = context & DEADLINE != 0;
        let scope_changed = context & STALE != 0;
        let durable = context & DURABLE != 0;
        let queue_timed_out = self.flags & QUEUE_TIMED_OUT != 0;
        let timed_out = deadline || queue_timed_out || self.flags & TIMED_OUT != 0;
        let cancelled = (interrupted && !deadline) || self.flags & CANCELLED != 0;
        let evidence_current = !interrupted && !timed_out && !cancelled && !scope_changed;
        let ok = evidence_current && total != 0 && total == self.count && self.first_failure == 0;
        let status = if cancelled {
            Status::Cancelled
        } else if scope_changed {
            Status::Stale
        } else if ok {
            Status::Passed
        } else {
            Status::Failed
        };
        let next = if ok && durable {
            Next::PassedDurable
        } else if ok {
            Next::Passed
        } else if cancelled {
            Next::Cancelled
        } else if self.flags & UNCONFIRMED != 0 {
            Next::Unconfirmed
        } else if self.first_admission != 0 && executed > 0 {
            Next::PartiallyBlocked
        } else if self.first_admission != 0 {
            Next::Blocked
        } else if scope_changed {
            Next::Stale
        } else {
            Next::Failed
        };
        Some(Outcome {
            ok,
            timed_out,
            queue_timed_out,
            cancelled,
            should_record: durable && evidence_current,
            validated: executed != 0 || reused != 0,
            status,
            next,
        })
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Failed = 1,
    Passed = 2,
    Cancelled = 3,
    Stale = 4,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Passed = 1,
    PassedDurable = 2,
    Cancelled = 3,
    Unconfirmed = 4,
    Blocked = 5,
    PartiallyBlocked = 6,
    Stale = 7,
    Failed = 8,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub timed_out: bool,
    pub queue_timed_out: bool,
    pub cancelled: bool,
    pub should_record: bool,
    pub validated: bool,
    pub status: Status,
    pub next: Next,
}

impl Outcome {
    pub fn encode(self) -> u32 {
        u32::from(self.ok)
            | (u32::from(self.timed_out) << 1)
            | (u32::from(self.queue_timed_out) << 2)
            | (u32::from(self.cancelled) << 3)
            | (u32::from(self.should_record) << 4)
            | (u32::from(self.validated) << 5)
            | ((self.status as u32) << 8)
            | ((self.next as u32) << 12)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_receipts_fold_identically_across_batches() {
        let rows = [
            OK,
            BLOCKED | NOT_EXECUTED,
            OK | REUSED,
            CANCELLED | UNCONFIRMED,
            TIMED_OUT,
        ];
        let all = Observations::default().fold(&rows).unwrap();
        assert_eq!(
            all.words(),
            [5, 3, 2, 2, (CANCELLED | UNCONFIRMED | TIMED_OUT).into()]
        );
        for split in 0..=rows.len() {
            let a = Observations::default().fold(&rows[..split]).unwrap();
            let rebuilt = Observations::from_words(a.words()).unwrap();
            assert_eq!(rebuilt.fold(&rows[split..]).unwrap(), all);
        }
        assert!(Observations::default().fold(&[256]).is_none());
        assert!(Observations::from_words([0, 0, 1, 0, 0]).is_none());
    }

    #[test]
    fn stale_retry_termination_and_deadline_cannot_be_mislabeled_as_passed() {
        let clean = Observations::default().fold(&[OK]).unwrap();
        let deadline = clean
            .outcome(1, INTERRUPTED | DEADLINE | DURABLE, 1, 0)
            .unwrap();
        assert_eq!(deadline.status, Status::Failed);
        assert!(deadline.timed_out && !deadline.cancelled && !deadline.should_record);
        let stale = clean.outcome(1, STALE | DURABLE, 1, 0).unwrap();
        assert_eq!((stale.status, stale.next), (Status::Stale, Next::Stale));
        assert!(!stale.ok && !stale.should_record);
        let uncertain = Observations::default()
            .fold(&[UNCONFIRMED, BLOCKED | NOT_EXECUTED])
            .unwrap();
        assert_eq!(
            uncertain.outcome(2, STALE, 1, 0).unwrap().next,
            Next::Unconfirmed
        );
        assert_eq!(
            uncertain.outcome(2, INTERRUPTED, 1, 0).unwrap().next,
            Next::Cancelled
        );
    }

    #[test]
    fn preserves_partial_evidence_and_distinguishes_admission_from_no_execution() {
        let partial = Observations::default()
            .fold(&[OK, BLOCKED | NOT_EXECUTED])
            .unwrap();
        let blocked = partial.outcome(3, DURABLE, 1, 0).unwrap();
        assert_eq!(
            (blocked.status, blocked.next),
            (Status::Failed, Next::PartiallyBlocked)
        );
        assert!(!blocked.ok && blocked.should_record && blocked.validated);
        let no_run = Observations::default()
            .fold(&[BLOCKED | NOT_EXECUTED | QUEUE_TIMED_OUT])
            .unwrap();
        let denied = no_run.outcome(1, DURABLE, 0, 0).unwrap();
        assert_eq!(denied.next, Next::Blocked);
        assert!(
            denied.timed_out
                && denied.queue_timed_out
                && !denied.validated
                && !denied.should_record
        );
        let reused = Observations::default().fold(&[OK | REUSED]).unwrap();
        let passed = reused.outcome(1, DURABLE, 0, 1).unwrap();
        assert_eq!(
            (passed.status, passed.next),
            (Status::Passed, Next::PassedDurable)
        );
        assert!(passed.ok && passed.validated && passed.should_record);
    }
}
