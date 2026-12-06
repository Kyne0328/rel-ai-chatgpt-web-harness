//! Bounded acknowledgements from this exact ordinary Work attachment.
//! Neither an audit trail nor retained activity, and never control authority.
use super::{Retained, safe_text, work_close};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

const WINDOW: usize = 3;
#[derive(Clone, Debug, PartialEq, Eq)]
struct PlanFence {
    revision: u64,
    digest: [u8; 32],
}
impl PlanFence {
    fn from(plan: &Value) -> Option<Self> {
        let revision = plan["revision"].as_u64().filter(|n| *n > 0)?;
        plan["steps"]
            .as_array()
            .filter(|steps| (1..=50).contains(&steps.len()))?;
        if !plan.as_object().is_some_and(|o| o.len() == 2) {
            return None;
        }
        let bytes = serde_json::to_vec(plan).ok()?;
        Some(Self {
            revision,
            digest: Sha256::digest(bytes).into(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminalKind {
    Completed,
    Cancelled,
}
impl TerminalKind {
    fn matches(self, action: &str) -> bool {
        matches!(
            (self, action),
            (Self::Completed, "finish" | "complete") | (Self::Cancelled, "cancel")
        )
    }
    fn evidence(self, row: &Value) -> Option<Value> {
        let (tool, field) = match self {
            Self::Completed => ("work.finish", "resultSummary"),
            Self::Cancelled => ("work.cancel", "terminalReason"),
        };
        let summary = safe_text(row[field].as_str()?, 500);
        (!summary.is_empty())
            .then(|| json!({"kind":"tool","outcome":"succeeded","tool":tool,"summary":summary}))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TerminalFence {
    kind: TerminalKind,
    stamp: i64,
    digest: [u8; 32],
}
const TERMINAL_KEYS: &[&str] = &[
    "status",
    "state",
    "endReason",
    "completionKnown",
    "validation",
    "endedAt",
    "completedAt",
    "cancelledAt",
    "resultSummary",
    "summary",
    "terminalReason",
    "plan",
    "progress",
    "currentStage",
    "currentActivity",
    "lastTool",
    "lastOutcome",
];
impl TerminalFence {
    fn from(row: &Value, stamp: i64) -> Option<Self> {
        if stamp <= 0
            || row["state"] != "ended"
            || !row["endedAt"]
                .as_str()
                .is_some_and(work_close::plausible_iso)
            || row["lastOutcome"] != "succeeded"
        {
            return None;
        }
        let kind = match row["status"].as_str()? {
            "completed"
                if row["completionKnown"] == true
                    && row["endReason"] == "explicit_completion"
                    && row["validation"] == "not_required"
                    && row["completedAt"] == row["endedAt"]
                    && row["cancelledAt"].is_null()
                    && row["summary"] == row["resultSummary"]
                    && row["lastTool"] == "work.finish" =>
            {
                TerminalKind::Completed
            }
            "cancelled"
                if row["completionKnown"] == false
                    && row["endReason"] == "explicit_cancellation"
                    && row["validation"] == "not_run"
                    && row["cancelledAt"] == row["endedAt"]
                    && row["completedAt"].is_null()
                    && row["lastTool"] == "work.cancel" =>
            {
                TerminalKind::Cancelled
            }
            _ => return None,
        };
        kind.evidence(row)?;
        let bytes =
            serde_json::to_vec(&TERMINAL_KEYS.iter().map(|k| &row[*k]).collect::<Vec<_>>()).ok()?;
        Some(Self {
            kind,
            stamp,
            digest: Sha256::digest(bytes).into(),
        })
    }
}

pub(super) fn maintained_terminal_matches(row: &Value, summary: &Value) -> bool {
    TERMINAL_KEYS.iter().all(|k| row[*k] == summary[*k])
}

/// In-process proof minted by the exact existing close transaction only.
/// It stores hashes rather than keeping the owner-authored terminal text.
pub(crate) struct ConfirmedClose {
    previous_plan: Option<PlanFence>,
    fence: TerminalFence,
    duplicate: bool,
    rollover_snapshot: Option<[u8; 32]>,
}
impl ConfirmedClose {
    pub(super) fn from(before: &Value, after: &Value, stamp: i64, duplicate: bool) -> Option<Self> {
        Some(Self {
            previous_plan: (!duplicate)
                .then(|| PlanFence::from(&before["plan"]))
                .flatten(),
            fence: TerminalFence::from(after, stamp)?,
            duplicate,
            rollover_snapshot: None,
        })
    }

    pub(super) fn with_rollover_snapshot(mut self, row: &Retained) -> Self {
        if !self.duplicate {
            self.rollover_snapshot = Some(rollover_snapshot(row));
        }
        self
    }
}

fn rollover_snapshot(row: &Retained) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"relai-confirmed-work-closure-v1\0");
    h.update(row.serialized.as_bytes());
    h.update(b"\0");
    h.update(row.summary_serialized.as_bytes());
    h.finalize().into()
}

#[derive(Clone, Copy)]
enum Acknowledged {
    Plan,
    Terminal,
}
#[derive(Default)]
pub(crate) struct PlanFeedback {
    fence: Option<PlanFence>,
    closed: Option<TerminalFence>,
    rollover_snapshot: Option<[u8; 32]>,
    acknowledged: VecDeque<Acknowledged>,
    uncertain: bool,
}
impl PlanFeedback {
    fn obscure(&mut self) {
        self.acknowledged.clear();
        self.fence = None;
        self.closed = None;
        self.rollover_snapshot = None;
        self.uncertain = true;
    }

    fn push(&mut self, fact: Acknowledged) {
        if self.acknowledged.len() == WINDOW {
            self.acknowledged.pop_front();
        }
        self.acknowledged.push_back(fact);
        if self.acknowledged.len() == WINDOW {
            self.uncertain = false;
        }
    }

    pub(crate) fn observe(
        &mut self,
        selected: Option<&str>,
        args: &Value,
        committed: Option<&Value>,
        confirmed: Option<&ConfirmedClose>,
    ) {
        let action = args["action"].as_str();
        if action == Some("begin") {
            if committed.is_some_and(|v| v["ok"] == true) {
                *self = Self::default();
            }
            return;
        }
        if selected.is_none() || args["work_id"].as_str() != selected || action == Some("status") {
            return;
        }
        // Failures cannot add acknowledgements, but they do not erase the
        // independently proven closure identity needed to recognize a retry.
        let Some(reply) =
            committed.filter(|v| v["ok"] == true && v["work_id"].as_str() == selected)
        else {
            let closed = self.closed.take();
            let snapshot = self.rollover_snapshot.take();
            self.obscure();
            self.closed = closed;
            self.rollover_snapshot = snapshot;
            return;
        };
        if let Some(proof) = confirmed
            && action.is_some_and(|a| proof.fence.kind.matches(a))
            && reply["duplicate"] == proof.duplicate
        {
            if proof.duplicate {
                // An externally closed or imported terminal row cannot be
                // enrolled by replay. Must already know this first close.
                if self.closed.as_ref() != Some(&proof.fence) {
                    self.obscure();
                    return;
                }
            } else {
                if self.fence.is_some() && self.fence != proof.previous_plan {
                    self.obscure();
                }
                self.closed = Some(proof.fence.clone());
                self.rollover_snapshot = proof.rollover_snapshot;
                self.fence = None;
            }
            self.push(Acknowledged::Terminal);
            return;
        }
        let Some(fence) = (action == Some("plan"))
            .then(|| PlanFence::from(&reply["plan"]))
            .flatten()
        else {
            self.obscure();
            return;
        };
        if self.closed.is_some()
            || self.fence.as_ref().is_some_and(|old| {
                fence.revision < old.revision || (fence.revision == old.revision && *old != fence)
            })
        {
            self.obscure();
        }
        self.fence = Some(fence);
        self.push(Acknowledged::Plan);
    }
    pub(super) fn project(&self, reply_task: &mut Value, row: &Value, stamp: i64) {
        if !self.may_project() {
            return;
        }
        let terminal = if let Some(closed) = &self.closed {
            if TerminalFence::from(row, stamp).as_ref() != Some(closed) {
                return;
            }
            closed.kind.evidence(row)
        } else {
            if reply_task["status"] != "planning"
                || PlanFence::from(&reply_task["plan"]) != self.fence
            {
                return;
            }
            None
        };
        let plan = json!({"kind":"tool","outcome":"succeeded","tool":"relai_work","summary":"Completed successfully"});
        let rows: Option<Vec<_>> = self
            .acknowledged
            .iter()
            .map(|ack| match ack {
                Acknowledged::Plan => Some(plan.clone()),
                Acknowledged::Terminal => terminal.clone(),
            })
            .collect();
        if let Some(rows) = rows {
            reply_task["recentEvidence"] = json!(rows);
        }
    }

    pub(crate) fn has_confirmed_close(&self) -> bool {
        self.closed.is_some() && self.rollover_snapshot.is_some()
    }

    pub(super) fn confirms_same_close(&self, row: &Retained) -> bool {
        self.has_confirmed_close()
            && TerminalFence::from(&row.value, row.updated).as_ref() == self.closed.as_ref()
            && self.rollover_snapshot == Some(rollover_snapshot(row))
    }

    pub(super) fn may_project(&self) -> bool {
        !self.uncertain && !self.acknowledged.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan() -> Value {
        json!({"revision":2,"steps":[{"id":"step","title":"Review","status":"blocked"}]})
    }
    fn count(f: &PlanFeedback, mut task: Value, row: &Value, stamp: i64) -> usize {
        f.project(&mut task, row, stamp);
        task["recentEvidence"].as_array().map_or(0, Vec::len)
    }
    #[test]
    fn terminal_feedback_requires_first_own_commit_and_same_immutable_fence() {
        let mut f = PlanFeedback::default();
        let p = plan();
        let before = json!({"status":"planning","plan":p});
        let row = json!({"status":"completed","state":"ended","completionKnown":true,"validation":"not_required",
            "endReason":"explicit_completion","endedAt":"2026-12-05T00:00:00.000Z","completedAt":"2026-12-05T00:00:00.000Z",
            "summary":"Original notes","resultSummary":"Original notes","lastOutcome":"succeeded","lastTool":"work.finish","plan":p});
        let close = json!({"action":"finish","work_id":"bound"});
        let success = json!({"ok":true,"work_id":"bound","duplicate":false});
        let retry = json!({"ok":true,"work_id":"bound","duplicate":true});
        let proof = ConfirmedClose::from(&before, &row, 200, false).unwrap();
        let reproved = ConfirmedClose::from(&row, &row, 200, true).unwrap();

        let mut foreign = PlanFeedback::default();
        foreign.observe(Some("bound"), &close, Some(&retry), Some(&reproved));
        assert_eq!(count(&foreign, json!({}), &row, 200), 0);

        f.observe(
            Some("bound"),
            &json!({"action":"plan","work_id":"bound"}),
            Some(&json!({"ok":true,"work_id":"bound","plan":p})),
            None,
        );
        f.observe(Some("bound"), &close, Some(&success), Some(&proof));
        assert_eq!(count(&f, json!({}), &row, 200), 2);
        assert_eq!(count(&f, json!({}), &row, 201), 0);
        let mut altered = row.clone();
        altered["summary"] = json!("stale");
        assert_eq!(count(&f, json!({}), &altered, 200), 0);
        assert!(!maintained_terminal_matches(&row, &altered));

        f.observe(Some("bound"), &close, Some(&retry), Some(&reproved));
        assert_eq!(count(&f, json!({}), &row, 200), 3);
        f.observe(
            Some("bound"),
            &json!({"action":"cancel","work_id":"bound"}),
            None,
            None,
        );
        assert_eq!(count(&f, json!({}), &row, 200), 0);
    }

    #[test]
    fn actual_noop_plan_feedback_without_event_writes_is_unchanged() {
        let mut feedback = PlanFeedback::default();
        let p = plan();
        let req = json!({"action":"plan","work_id":"bound"});
        let receipt = json!({"ok":true,"work_id":"bound","plan":p});
        let task = json!({"status":"planning","plan":p});
        for _ in 0..2 {
            feedback.observe(Some("bound"), &req, Some(&receipt), None);
        }
        feedback.observe(
            Some("bound"),
            &json!({"action":"plan","work_id":"foreign"}),
            None,
            None,
        );
        assert_eq!(count(&feedback, task.clone(), &task, 200), 2);
        feedback.observe(Some("bound"), &req, None, None);
        assert_eq!(count(&feedback, task.clone(), &task, 200), 0);
        for _ in 0..3 {
            feedback.observe(Some("bound"), &req, Some(&receipt), None);
        }
        assert_eq!(count(&feedback, task.clone(), &task, 200), 3);
    }
}
