//! Offline validation receipt and freshness state machine for fixed inert
//! cases. There are no process, storage, worktree, workflow, or MCP adapters.
use serde_json::{Value, json};

const INITIAL: &str = "fixture-initial-repository-evidence";
const CHANGED: &str = "fixture-replaced-repository-evidence";
const SCOPE: &[&str] = &["fixture-input.txt"];
const NO_CHECKS: &str = "Validation status: NOT RUN. No validation checks were detected or executed. This is not a passed validation. Define a check/test/build script or pass an explicit check.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Passed,
    Failed,
    Continued,
    Cancelled,
    Interrupted,
    Timeout,
    QueueTimeout,
    Unconfirmed,
    UnknownTermination,
    NotRun,
    Skipped,
    Stale,
    Reused,
    ReuseFingerprintMismatch,
    ReuseGenerationMismatch,
    ReuseCommandMismatch,
    ReuseUnsettled,
}

impl Case {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "passed" => Self::Passed,
            "failed" => Self::Failed,
            "continued" => Self::Continued,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "timeout" => Self::Timeout,
            "queue-timeout" => Self::QueueTimeout,
            "unconfirmed" => Self::Unconfirmed,
            "unknown-termination" => Self::UnknownTermination,
            "not-run" => Self::NotRun,
            "skipped" => Self::Skipped,
            "stale" => Self::Stale,
            "reused" => Self::Reused,
            "reuse-fingerprint-mismatch" => Self::ReuseFingerprintMismatch,
            "reuse-generation-mismatch" => Self::ReuseGenerationMismatch,
            "reuse-command-mismatch" => Self::ReuseCommandMismatch,
            "reuse-unsettled" => Self::ReuseUnsettled,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Lint,
    Types,
}

impl Check {
    fn label(self) -> &'static str {
        match self {
            Self::Lint => "fixture:lint",
            Self::Types => "fixture:types",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Lint => "catalog:fixture:lint",
            Self::Types => "catalog:fixture:types",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Passed,
    Failed,
    Cancelled,
    Timeout,
    QueueTimeout,
    Unconfirmed,
    UnknownTermination,
    Reused,
}

impl Outcome {
    fn ok(self) -> bool {
        matches!(self, Self::Passed | Self::Reused)
    }
    fn executed(self) -> bool {
        !matches!(self, Self::QueueTimeout | Self::Reused)
    }
    fn completed(self) -> bool {
        self != Self::Cancelled && (self.executed() || self == Self::Reused)
    }
    fn unconfirmed(self) -> bool {
        matches!(self, Self::Unconfirmed | Self::UnknownTermination)
    }

    fn facts(self, check: Check) -> Value {
        if self == Self::Reused {
            return json!({"command":check.label(),"cwd":".","ok":true,"reused":true});
        }
        let exit = match self {
            Self::Passed | Self::Unconfirmed | Self::UnknownTermination => 0,
            Self::Failed => 7,
            _ => -1,
        };
        let mut result = json!({
            "command":check.label(),"cwd":".","ok":self.ok(),"executed":self.executed(),
            "exitCode":exit,"durationMs":1,"queueWaitMs":0,
        });
        let extra = match self {
            Self::Passed => json!({"stdout":"fixed success","terminationConfirmed":true}),
            Self::Failed => json!({"stderr":"fixed failure","terminationConfirmed":true}),
            Self::Cancelled => json!({"cancelled":true,"terminationConfirmed":true}),
            Self::Timeout => json!({"timedOut":true,"terminationConfirmed":true}),
            Self::QueueTimeout => admission(),
            Self::Unconfirmed => json!({"terminationConfirmed":false}),
            Self::UnknownTermination => json!({"terminationConfirmed":null}),
            Self::Reused => unreachable!(),
        };
        result
            .as_object_mut()
            .expect("fixture receipt object")
            .extend(extra.as_object().expect("fixture facts").clone());
        result
    }
}

fn admission() -> Value {
    json!({"admissionBlocked":true,"queueTimedOut":true,"errorCode":"HOST_RESOURCE_QUEUE_TIMEOUT",
        "blockedResource":"fixtureSlot","resourceReason":"Fixture slot unavailable.","retryable":true})
}

#[derive(Clone, Copy)]
struct Cursor {
    fingerprint: &'static str,
    task_generation: u64,
    workspace_generation: u64,
}

#[derive(Clone, Copy)]
struct StoredCheck {
    check: Check,
    at: Cursor,
    outcome: Outcome,
}

impl StoredCheck {
    // This is the eligibility predicate for a locally typed example of a
    // released check receipt. No user JSON can become a StoredCheck.
    fn reusable(self, check: Check, current: Cursor) -> bool {
        self.outcome == Outcome::Passed
            && self.check == check
            && !self.at.fingerprint.is_empty()
            && self.at.fingerprint == current.fingerprint
            && self.at.task_generation == current.task_generation
            && self.at.workspace_generation == current.workspace_generation
    }
}

struct Run<'a> {
    expected: &'a [Check],
    results: Vec<(Check, Outcome)>,
    state: RunState,
    stop_on_failure: bool,
    task: bool,
    initial: Cursor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunState {
    InProgress,
    FailedStop,
    Cancelled,
}

impl<'a> Run<'a> {
    fn new(expected: &'a [Check], task: bool, stop_on_failure: bool) -> Self {
        Self {
            expected,
            results: vec![],
            state: RunState::InProgress,
            stop_on_failure,
            task,
            initial: Cursor {
                fingerprint: INITIAL,
                task_generation: 4,
                workspace_generation: 6,
            },
        }
    }

    fn reuse(&mut self, check: Check, older: StoredCheck) -> Result<bool, &'static str> {
        self.ensure_next(check)?;
        if !self.task || !older.reusable(check, self.initial) {
            return Ok(false);
        }
        self.results.push((check, Outcome::Reused));
        Ok(true)
    }

    fn observe(&mut self, check: Check, outcome: Outcome) -> Result<(), &'static str> {
        self.ensure_next(check)?;
        // Reuse must pass the typed state predicate, never enter via an event.
        if outcome == Outcome::Reused {
            return Err("Unverified validation reuse.");
        }
        self.results.push((check, outcome));
        if outcome == Outcome::Cancelled {
            self.state = RunState::Cancelled;
        } else if !outcome.ok() && self.stop_on_failure {
            self.state = RunState::FailedStop;
        }
        Ok(())
    }

    fn ensure_next(&self, check: Check) -> Result<(), &'static str> {
        if self.state != RunState::InProgress
            || self.expected.get(self.results.len()) != Some(&check)
        {
            return Err("Validation observation is out of order or the run already stopped.");
        }
        Ok(())
    }

    fn interrupt(&mut self) -> Result<(), &'static str> {
        if self.state != RunState::InProgress || self.results.len() == self.expected.len() {
            return Err("Validation interruption is out of order.");
        }
        self.state = RunState::Cancelled;
        Ok(())
    }

    fn finish(
        self,
        after: Option<&'static str>,
        skip_duplicate: bool,
    ) -> Result<Value, &'static str> {
        let skipped = if skip_duplicate {
            json!([{"command":"fixture:lint","cwd":".","reason":"duplicate"}])
        } else {
            json!([])
        };
        let mut result = json!({
            "workspace":"fixture","level":"standard","validationLevel":"standard",
            "validationLevelReason":"fixture selection","changedFiles":SCOPE,
            "policy": {"trusted":true,"sessionActive":false,"source":"fixture"},
            "skippedChecks":skipped,"aliasNormalizations":0,
        });
        let cancelled = self.state == RunState::Cancelled;
        if !cancelled && after.is_none_or(str::is_empty) {
            return Err("Validation needs complete final repository evidence.");
        }
        let final_fingerprint = if cancelled {
            self.initial.fingerprint
        } else {
            after.expect("checked final evidence")
        };
        result["validationFingerprint"] = json!(final_fingerprint);
        result["validationScope"] = json!(SCOPE);
        let checks: Vec<_> = self.expected.iter().map(|unit| unit.label()).collect();
        result["checks"] = json!(checks);
        result["commands"] = json!(checks);
        let visible: Vec<_> = self
            .results
            .iter()
            .map(|(check, outcome)| outcome.facts(*check))
            .collect();
        result["results"] = json!(visible);
        if checks.is_empty() {
            result["ok"] = json!(false);
            result["validated"] = json!(false);
            result["validationStatus"] = json!("not_run");
            result["message"] = json!(NO_CHECKS);
            return Ok(wrap(result, vec![], vec![]));
        }
        let seen = self.results.len();
        if seen < checks.len() && self.state == RunState::InProgress {
            return Err("Validation run has incomplete observations.");
        }
        let ran = self
            .results
            .iter()
            .filter(|(_, status)| status.executed())
            .count();
        let completed = self
            .results
            .iter()
            .filter(|(_, status)| status.completed())
            .count();
        let reused: Vec<_> = self
            .results
            .iter()
            .filter(|(_, status)| *status == Outcome::Reused)
            .map(|(check, _)| check.id())
            .collect();
        let failures: Vec<_> = self
            .results
            .iter()
            .filter(|(_, status)| !status.ok())
            .collect();
        let unconfirmed = self.results.iter().any(|(_, status)| status.unconfirmed());
        let admission_blocked = self
            .results
            .iter()
            .any(|(_, status)| *status == Outcome::QueueTimeout);
        let timed_out = admission_blocked
            || self
                .results
                .iter()
                .any(|(_, status)| *status == Outcome::Timeout);
        let scope_changed = !cancelled && final_fingerprint != self.initial.fingerprint;
        let ok = !cancelled
            && !timed_out
            && !scope_changed
            && failures.is_empty()
            && seen == checks.len();
        let status = if cancelled {
            "cancelled"
        } else if scope_changed {
            "stale"
        } else if ok {
            "passed"
        } else {
            "failed"
        };
        let action = if ok && self.task {
            "Validation passed for the current repository state and was recorded for this durable work session."
        } else if ok {
            "Validation passed for the current repository state."
        } else if cancelled {
            "Validation was cancelled; partial results are preserved as evidence."
        } else if unconfirmed {
            "Validation is inconclusive because process-tree termination could not be confirmed. Recover the owned process before rerunning checks."
        } else if admission_blocked && ran != 0 {
            "Some validation checks did not start because host resource admission was blocked. Fixture slot unavailable. Wait for an execution slot to become available, then retry validation."
        } else if admission_blocked {
            "Validation checks did not start because host resource admission was blocked. Fixture slot unavailable. Wait for an execution slot to become available, then retry validation."
        } else if scope_changed {
            "Validation became stale because relevant repository content changed while checks were running."
        } else {
            "One or more requested validation checks failed; review the failing validation results, correct the checks or code, then rerun validation."
        };
        if let Some((check, _)) = failures.first() {
            result["failedCheck"] = json!(check.label());
        }
        if admission_blocked {
            result
                .as_object_mut()
                .expect("receipt object")
                .extend(admission().as_object().expect("admission facts").clone());
        }
        if timed_out {
            result["timedOut"] = json!(true);
        }
        result.as_object_mut().expect("receipt object").extend(json!({
            "ok":ok,"validated":ran + reused.len() > 0,"validationStatus":status,
            "cancelled":cancelled,"completedUnits":completed,"executedUnits":ran,
            "totalUnits":checks.len(),"reusedUnits":reused.len(),"reusedChecks":reused,"nextAction":action,
            "execution":{"maxConcurrentSteps":usize::from(seen>0),"stepCount":checks.len(),"parallelGroupCount":0,
                "completedStepCount":seen,"failedStepCount":failures.len()},
        }).as_object().expect("final facts").clone());
        let evidence = if self.task && !scope_changed && !cancelled && !timed_out {
            self.results
                .iter()
                .filter(|(_, outcome)| *outcome == Outcome::Passed)
                .map(|(check, _)| check.id())
                .collect()
        } else {
            vec![]
        };
        let unstarted = self
            .expected
            .iter()
            .skip(seen)
            .map(|check| check.label())
            .collect();
        Ok(wrap(result, evidence, unstarted))
    }
}

fn wrap(validation: Value, evidence: Vec<&str>, unstarted: Vec<&str>) -> Value {
    json!({
        "fixtureOnly":true,"executionAllowed":false,"authoritative":false,
        "validation":validation,"evidenceCandidateCheckIds":evidence,"unobservedChecks":unstarted,
    })
}

pub fn preview(case: Case) -> Result<Value, &'static str> {
    use Case as C;
    use Check::{Lint, Types};
    let checks: &[Check] = match case {
        C::NotRun => &[],
        C::Skipped
        | C::Reused
        | C::ReuseFingerprintMismatch
        | C::ReuseGenerationMismatch
        | C::ReuseCommandMismatch
        | C::ReuseUnsettled => &[Lint],
        _ => &[Lint, Types],
    };
    let task = matches!(
        case,
        C::Passed
            | C::Continued
            | C::Stale
            | C::Reused
            | C::ReuseFingerprintMismatch
            | C::ReuseGenerationMismatch
            | C::ReuseCommandMismatch
            | C::ReuseUnsettled
    );
    let mut run = Run::new(checks, task, case != C::Continued);
    match case {
        C::Passed | C::Stale => {
            run.observe(Lint, Outcome::Passed)?;
            run.observe(Types, Outcome::Passed)?;
        }
        C::Failed => run.observe(Lint, Outcome::Failed)?,
        C::Continued => {
            run.observe(Lint, Outcome::Failed)?;
            run.observe(Types, Outcome::Passed)?;
        }
        C::Cancelled => {
            run.observe(Lint, Outcome::Passed)?;
            run.observe(Types, Outcome::Cancelled)?;
        }
        C::Interrupted => {
            run.observe(Lint, Outcome::Passed)?;
            run.interrupt()?;
        }
        C::Timeout => run.observe(Lint, Outcome::Timeout)?,
        C::QueueTimeout => run.observe(Lint, Outcome::QueueTimeout)?,
        C::Unconfirmed => run.observe(Lint, Outcome::Unconfirmed)?,
        C::UnknownTermination => run.observe(Lint, Outcome::UnknownTermination)?,
        C::NotRun => (),
        C::Skipped => run.observe(Lint, Outcome::Passed)?,
        C::Reused
        | C::ReuseFingerprintMismatch
        | C::ReuseGenerationMismatch
        | C::ReuseCommandMismatch
        | C::ReuseUnsettled => {
            let mut older = StoredCheck {
                check: Lint,
                at: run.initial,
                outcome: Outcome::Passed,
            };
            match case {
                C::ReuseFingerprintMismatch => older.at.fingerprint = CHANGED,
                C::ReuseGenerationMismatch => older.at.workspace_generation -= 1,
                C::ReuseCommandMismatch => older.check = Types,
                C::ReuseUnsettled => older.outcome = Outcome::UnknownTermination,
                _ => (),
            }
            if !run.reuse(Lint, older)? {
                run.observe(Lint, Outcome::Passed)?;
            }
        }
    }
    run.finish(
        Some(if case == C::Stale { CHANGED } else { INITIAL }),
        case == C::Skipped,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_missing_or_out_of_order_evidence_does_not_pass() {
        let mut run = Run::new(&[Check::Lint, Check::Types], true, true);
        assert!(run.observe(Check::Types, Outcome::Passed).is_err());
        assert!(run.observe(Check::Lint, Outcome::Reused).is_err());
        run.observe(Check::Lint, Outcome::Passed).unwrap();
        assert!(run.observe(Check::Lint, Outcome::Passed).is_err());
        assert!(run.finish(Some(INITIAL), false).is_err());
        let mut run = Run::new(&[Check::Lint], true, true);
        run.observe(Check::Lint, Outcome::Passed).unwrap();
        assert!(run.finish(None, false).is_err());
        let mut run = Run::new(&[Check::Lint, Check::Types], true, true);
        run.observe(Check::Lint, Outcome::Failed).unwrap();
        assert!(run.observe(Check::Types, Outcome::Passed).is_err());
        let stopped = run.finish(Some(INITIAL), false).unwrap();
        assert_eq!(stopped["validation"]["ok"], false);
        assert_eq!(stopped["unobservedChecks"], json!(["fixture:types"]));
    }
}
