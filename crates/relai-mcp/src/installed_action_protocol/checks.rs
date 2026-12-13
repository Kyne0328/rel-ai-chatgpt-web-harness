//! Ordinary installed relai_validate:checks. The authenticated Work queue
//! and mutation journal remain with the service. Rust alone selects units,
//! asks for a bounded revalidation, and decides evidence and completion.
//! Neither a command nor a pathname is ever returned to the host as a grant.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION, WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile, workspace};
use relai_config_domain::config::trim;
use relai_diagnostics_presentation::validation::{Next, Observations, Status};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, Read, Write},
    os::unix::fs::MetadataExt,
};

const DENIED: &str = "NATIVE_CHECKS_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
// Up to 51 direct fields x 20k UTF-16 units plus 100k checksText, escaped.
// This post-Go private list is not an increase to the MCP request limit.
const MAX_INPUT: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    root_identity: [String; 2],
    stop_on_failure: bool,
    full_output: bool,
    complete: bool,
}

impl LiveReadProfile {
    pub fn prepare_installed_checks(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "checks"
            || scope.work.as_deref().is_some_and(|w| trim(w).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
            || (scope.complete && scope.work.is_none())
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    let selected =
                        workspace::resolve(config, &scope.workspace).map_err(|_| DENIED)?;
                    if selected.alias != scope.workspace {
                        return Err(DENIED);
                    }
                    let root = File::open(&selected.root).map_err(|_| DENIED)?;
                    let verify = || {
                        let held = root.metadata().map_err(|_| DENIED)?;
                        let now = selected.root.metadata().map_err(|_| DENIED)?;
                        if !held.is_dir()
                            || (held.dev(), held.ino()) != (now.dev(), now.ino())
                            || [held.dev().to_string(), held.ino().to_string()]
                                != scope.root_identity
                        {
                            return Err(DENIED);
                        }
                        Ok(())
                    };
                    verify()?;
                    channel.started()?;
                    let outcome = channel.checks(
                        &scope.workspace,
                        scope.work.is_some(),
                        scope.stop_on_failure,
                        scope.full_output,
                        scope.complete,
                    );
                    verify()?;
                    outcome
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host<T> {
    version: u8,
    request_id: String,
    checks: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    command: String,
    cwd: String,
    text: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    attempt: u8,
    candidates: Vec<Candidate>,
}

impl Inputs {
    fn select(&self) -> Result<Vec<usize>, &'static str> {
        let mut positions = Vec::new();
        let mut seen = BTreeSet::new();
        for (position, unit) in self.candidates.iter().enumerate() {
            let command = unit.command.as_str();
            if command.contains('\0')
                || unit.cwd.contains('\0')
                || unit.cwd.is_empty()
                || command.encode_utf16().count() > if unit.text { 100_000 } else { 20_000 }
            {
                return Err(INVALID);
            }
            if !command.is_empty() && seen.insert((command, unit.cwd.as_str())) {
                positions.push(position);
            }
        }
        Ok(positions)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Facts {
    attempt: u8,
    words: Vec<u16>,
    executed: u32,
    reused: u32,
    interrupted: bool,
    deadline_expired: bool,
    scope_changed: bool,
}

pub(super) struct Options {
    pub durable: bool,
    pub stop: bool,
    pub full: bool,
    pub complete: bool,
}

fn exchange<T: DeserializeOwned>(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    request: Value,
) -> Result<T, &'static str> {
    let frame = json!({"version":VERSION,"requestId":id,"checksRequest":request});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    let n = input
        .take(MAX_INPUT + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > MAX_INPUT || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let answer: Host<T> = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if answer.version != VERSION || answer.request_id != id {
        return Err(DENIED);
    }
    Ok(answer.checks)
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    options: Options,
) -> ActionResult {
    for attempt in 0..=1u8 {
        let available: Inputs = exchange(
            input, output, id, json!({"phase":"inputs","attempt":attempt}),
        )?;
        if available.attempt != attempt {
            return Err(DENIED);
        }
        let positions = available.select()?;
        let total = u32::try_from(positions.len()).map_err(|_| DENIED)?;
        if total == 0 {
            return Ok(json!({"ok":false,"workspace":alias,"attempt":attempt,
                "totalUnits":0,"validationStatus":"not_run","finalize":false}));
        }
        let facts: Facts = exchange(
            input, output, id, json!({"phase":"plan","attempt":attempt,"positions":positions,
                "stopOnFailure":options.stop,"fullOutput":options.full,
                "tailChars":if options.full { 40_000 } else { 4_000 }}),
        )?;
        if facts.attempt != attempt
            || facts.executed.saturating_add(facts.reused) as usize > facts.words.len()
        {
            return Err(DENIED);
        }
        let context = u32::from(facts.interrupted)
            | (u32::from(facts.deadline_expired) << 1)
            | (u32::from(facts.scope_changed) << 2)
            | (u32::from(options.durable) << 3);
        let observations = Observations::default().fold(&facts.words).ok_or(DENIED)?;
        let result = observations
            .outcome(total, context, facts.executed, facts.reused)
            .ok_or(DENIED)?;
        // This is the stock one-shot completion freshness retry. Never
        // reissue a failed exchange or an interrupted / uncertain command.
        let [_, completed, failed, blocked, flags] = observations.words();
        if attempt == 0 && options.complete && facts.scope_changed
            && !facts.interrupted && !result.cancelled && flags & 128 == 0
        {
            continue;
        }
        let status = match result.status {
            Status::Failed => "failed",
            Status::Passed => "passed",
            Status::Cancelled => "cancelled",
            Status::Stale => "stale",
        };
        let recovery = match result.next {
            Next::Passed => "passed",
            Next::PassedDurable => "passed_durable",
            Next::Cancelled => "cancelled",
            Next::Unconfirmed => "unconfirmed",
            Next::Blocked => "blocked",
            Next::PartiallyBlocked => "partially_blocked",
            Next::Stale => "stale",
            Next::Failed => "failed",
        };
        return Ok(json!({"workspace":alias,"attempt":attempt,"totalUnits":total,
            "completedUnits":completed,"failed":failed,"blocked":blocked,
            "cancelledCheck":flags & 8 != 0,"ok":result.ok,"validated":result.validated,
            "validationStatus":status,"recovery":recovery,"cancelled":result.cancelled,
            "timedOut":result.timed_out,"queueTimedOut":result.queue_timed_out,
            "shouldRecord":result.should_record,"finalize":options.complete && result.ok}));
    }
    Err(DENIED)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options { durable:true, stop:true, full:false, complete:true }
    }

    fn frame(data: Value) -> String {
        format!("{}\n", json!({"version":VERSION,"requestId":"same","checks":data}))
    }

    fn pair(attempt: u8, words: &[u16], stale: bool) -> String {
        let candidates: Vec<_> = (0..words.len()).map(|i| {
            json!({"command":format!("unit-{i}"),"cwd":".","text":false})
        }).collect();
        frame(json!({"attempt":attempt,"candidates":candidates}))
            + &frame(json!({"attempt":attempt,"words":words,
                "executed":words.iter().filter(|&&word| word & 6 == 0).count(),
                "reused":words.iter().filter(|&&word| word & 4 != 0).count(),
                "interrupted":false,"deadlineExpired":false,"scopeChanged":stale}))
    }

    fn evaluate(data: String) -> ActionResult {
        run(&mut data.as_bytes(), &mut Vec::new(), "same", "app", options())
    }

    #[test]
    fn checks_select_in_order_by_command_and_cwd_and_keep_field_limits() {
        let candidate = |command: &str, cwd: &str, text| Candidate {
            command:command.to_owned(), cwd:cwd.to_owned(), text,
        };
        let mut input = Inputs {attempt:0, candidates:vec![
            candidate("lint", ".", false), candidate("", ".", false),
            candidate("lint", ".", true), candidate("lint", "package", false),
            candidate(&"x".repeat(100_000), ".", true),
        ]};
        assert_eq!(input.select().unwrap(), vec![0,3,4]);
        input.candidates[4].command.push('x');
        assert!(input.select().is_err());
        input.candidates[4] = candidate(&"x".repeat(20_001), ".", false);
        assert!(input.select().is_err());
    }

    #[test]
    fn checks_only_finalize_current_work_after_one_freshness_retry() {
        let current = evaluate(pair(0, &[1, 5], false)).unwrap();
        assert_eq!(current["completedUnits"], 2);
        assert_eq!(current["finalize"], true);
        let retried = evaluate(pair(0, &[1], true) + &pair(1, &[1], false)).unwrap();
        assert_eq!(retried["attempt"], 1);
        assert_eq!(retried["finalize"], true);
        let stale = evaluate(pair(0, &[1], true) + &pair(1, &[1], true)).unwrap();
        assert_eq!(stale["validationStatus"], "stale");
        assert_eq!(stale["shouldRecord"], false);
        assert_eq!(stale["finalize"], false);
        assert!(evaluate(pair(0, &[1], true) + &pair(0, &[1], false)).is_err());
        assert!(evaluate(pair(0, &[1], false).replace("same", "foreign")).is_err());
        assert!(evaluate(pair(0, &[256], false)).is_err());
    }

    #[test]
    fn checks_preserve_partial_evidence_without_mistaking_lost_units_for_success() {
        let blocked = evaluate(pair(0, &[1, 66], false)).unwrap();
        assert_eq!(blocked["blocked"], 2);
        assert_eq!(blocked["recovery"], "partially_blocked");
        assert_eq!(blocked["completedUnits"], 1);
        assert_eq!(blocked["shouldRecord"], true);
        assert_eq!(blocked["finalize"], false);
        for (word, expected) in [(8,"cancelled"), (128,"unconfirmed"), (32,"failed")] {
            let result = evaluate(pair(0, &[word], false)).unwrap();
            assert_eq!(result["recovery"], expected);
            assert_eq!(result["finalize"], false);
        }
        let empty = evaluate(frame(json!({"attempt":0,"candidates":[]}))).unwrap();
        assert_eq!(empty["validationStatus"], "not_run");
    }
}
