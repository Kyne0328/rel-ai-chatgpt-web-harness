//! Installed relai_work:result. The host owns live operation storage, its
//! completion notification and opaque body bytes. Rust chooses the exact
//! admissible record, wait, final refresh, body, receipt and recovery policy.
//! No controller, task mutation, journal write or cancellation capability
//! crosses this boundary. A large existing reply is never a new private frame.
use crate::{
    installed_action_protocol::{
        ActionResult, EffectChannel, InstalledAction, InstalledPreparedAction,
        InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

mod status;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const UNAVAILABLE: &str = "FALLBACK_RECOVERY_UNAVAILABLE";
const SUMMARY: &[&str] = &[
    "ok",
    "executed",
    "commandSucceeded",
    "exitCode",
    "errorCode",
    "validationStatus",
    "timedOut",
    "cancelled",
    "rootExitConfirmed",
    "terminationConfirmed",
    "mutationUnknown",
    "cleanupPending",
    "outputFinalizationTimedOut",
    "outputFinalizationError",
    "mutationOwnershipPersistenceError",
    "stdoutOutputRef",
    "stderrOutputRef",
    "stdoutBytes",
    "stderrBytes",
    "stdoutTruncated",
    "stderrTruncated",
    "stdoutSpillTruncated",
    "stderrSpillTruncated",
];
const OPTIONAL: &[&str] = &[
    "workId",
    "durability",
    "persistenceError",
    "noticePersistenceError",
    "phase",
    "timeline",
    "executionRecovery",
    "resultRetention",
    "updatedAt",
    "cancellationRequestedAt",
    "completedAt",
    "error",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    present: bool,
    object: bool,
    truncated: bool,
    compacted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    operation_id: String,
    workspace: String,
    work_id: String,
    notice_scope: String,
    status: String,
    phase: String,
    observed_ms: u64,
    started_ms: u64,
    completed_ms: u64,
    deadline_ms: u64,
    revision: u64,
    live: bool,
    persisted_compacted: bool,
    is_error: bool,
    has_output: bool,
    fields: BTreeSet<String>,
    // In order: live structured content, retained result, nested live result.
    bodies: [Body; 3],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    principal: String,
    interrupted: bool,
    record: Option<Record>,
}

struct ResultQuery {
    operation_id: String,
    workspace: String,
    work_id: String,
    wait_ms: u64,
    principal: String,
    aliases: BTreeSet<String>,
    connector: bool,
}

impl ResultQuery {
    fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("result")
            || args.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "action"
                        | "operationId"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "waitMs"
                        | "maxResponseBytes"
                )
            })
        {
            return Err(INVALID);
        }
        Self::receipt_scope(args, principal, aliases, connector, false)
    }

    fn receipt_scope(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
        status: bool,
    ) -> Result<Self, &'static str> {
        let operation_id = match args.get("operationId") {
            None if status => "",
            Some(Value::String(id)) if id.strip_prefix("fallback_").is_some_and(|tail| {
                (20..=160).contains(&tail.len())
                    && tail.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
            }) => id.as_str(),
            _ => return Err(INVALID),
        };
        let text = |key: &str| {
            args.get(key).map_or(Ok(""), |value| {
                value
                    .as_str()
                    .map(relai_config_domain::config::trim)
                    .ok_or(INVALID)
            })
        };
        let workspace = text("workspace")?.to_owned();
        let work_id = text("work_id")?.to_owned();
        let independent = args
            .get("independent")
            .map_or(Ok(false), |value| value.as_bool().ok_or(INVALID))?;
        if independent && !work_id.is_empty() {
            return Err("TASK_SCOPE_CONFLICT");
        }
        if !workspace.is_empty() && !aliases.contains(&workspace) {
            return Err("WORKSPACE_NOT_CONFIGURED");
        }
        if !relai_work::read_authority::fingerprint_valid(principal) {
            return Err("AUTHORIZATION_DENIED");
        }
        let wait_ms = args
            .get("waitMs")
            .map_or(Ok(if connector && !status { 5000 } else { 0 }), |value| {
                value.as_u64().filter(|n| *n <= 5000).ok_or(INVALID)
            })?;
        if args.get("maxResponseBytes").is_some_and(|value| {
            !value
                .as_u64()
                .is_some_and(|n| (2048..=524_288).contains(&n))
        }) {
            return Err(INVALID);
        }
        Ok(Self {
            operation_id: operation_id.to_owned(),
            workspace,
            work_id,
            wait_ms,
            principal: principal.to_owned(),
            aliases,
            connector,
        })
    }

    fn observe(
        &self,
        channel: &mut dyn EffectChannel,
        wait_ms: u64,
    ) -> Result<Observation, &'static str> {
        let mut observed: Observation =
            serde_json::from_value(channel.operation_result(wait_ms)?).map_err(|_| UNAVAILABLE)?;
        if observed.principal != self.principal {
            return Err("AUTHORIZATION_DENIED");
        }
        // Connector delivery is principal- and alias-scoped. A local stdio
        // administrator can still recover older records with no notice scope.
        observed.record = observed.record.filter(|record| {
            record.operation_id == self.operation_id && self.permits(record)
        });
        Ok(observed)
    }

    fn permits(&self, record: &Record) -> bool {
        (self.work_id.is_empty() || self.work_id == record.work_id)
            && (self.workspace.is_empty() || self.workspace == record.workspace)
            && (!self.connector
                || (record.notice_scope == self.principal && self.aliases.contains(&record.workspace)))
    }

    fn missing(&self, sequence: usize) -> Value {
        json!({
            "ok":false,"sequence":sequence,"operationId":self.operation_id,"errorCode":"OPERATION_NOT_FOUND",
            "error":"Operation is unavailable, expired, or outside this principal/workspace scope.",
            "nextAction":"Inspect authorized workspace history. Do not repeat a mutation only to recover its result."
        })
    }

    fn call(&self, channel: &mut dyn EffectChannel) -> ActionResult {
        let first = self.observe(channel, 0)?;
        let Some(record) = first.record else {
            return Ok(self.missing(1));
        };
        if self.wait_ms == 0 || record.status != "running" {
            return Ok(record.plan(1, false));
        }
        if first.interrupted {
            return Ok(record.plan(1, true));
        }
        let refreshed = self.observe(channel, self.wait_ms)?;
        let Some(latest) = refreshed.record else {
            return Ok(self.missing(2));
        };
        if latest.notice_scope != record.notice_scope
            || latest.workspace != record.workspace
            || latest.work_id != record.work_id
            || latest.started_ms != record.started_ms
            || latest.revision < record.revision
        {
            return Err(UNAVAILABLE);
        }
        Ok(latest.plan(2, refreshed.interrupted))
    }
}

impl Record {
    fn poll_ms(&self, elapsed: u64) -> u64 {
        if self.fields.contains("cancellationRequestedAt")
            || matches!(
                self.phase.as_str(),
                "stopping"
                    | "exited"
                    | "draining-output"
                    | "drained"
                    | "reconciling"
                    | "persisting"
            )
        {
            return 1000;
        }
        match elapsed {
            0..10_000 => 1000,
            10_000..30_000 => 5000,
            30_000..60_000 => 10_000,
            60_000..120_000 => 30_000,
            120_000..300_000 => 60_000,
            _ => 120_000,
        }
    }

    fn plan(&self, sequence: usize, interrupted: bool) -> Value {
        let running = self.status == "running";
        let elapsed = if running || self.completed_ms == 0 {
            self.observed_ms
        } else {
            self.completed_ms
        }
        .saturating_sub(self.started_ms);
        let body = self.bodies.iter().position(|item| item.present);
        let slot = body.filter(|&index| self.bodies[index].object);
        let compacted = self.persisted_compacted && !self.live;
        let mut operation = json!({
            "operationId":self.operation_id, "status":self.status, "revision":self.revision.max(1),
            "elapsedMs":elapsed, "resultAvailable":slot.is_some()
        });
        if self.persisted_compacted {
            operation["persistedResultCompacted"] = json!(true);
        }
        if body.is_some() {
            operation["resultSource"] = json!(if self.live { "live" } else { "retained" });
        }
        if let Some(index) = slot {
            let item = &self.bodies[index];
            operation["resultTruncated"] = json!(compacted || item.truncated || item.compacted);
        }
        if compacted {
            operation["resultTruncated"] = json!(true);
            operation["nextAction"] = json!(
                "Only a compacted retained result remains. Read available output references or inspect artifacts read-only. A larger response budget cannot restore omitted data; do not rerun the mutation."
            );
        }
        if self.deadline_ms > 0 {
            operation["remainingMs"] = json!(self.deadline_ms.saturating_sub(self.observed_ms));
        }
        if running {
            operation["pollAfterMs"] = json!(self.poll_ms(elapsed));
        }
        if self.fields.contains("cancellationRequestedAt") {
            operation["stopping"] = json!(true);
        }
        if self.is_error {
            operation["isError"] = json!(true);
        }
        if interrupted {
            operation["retrievalInterrupted"] = json!(true);
            operation["recovery"] = json!({"action":"result", "operationId":self.operation_id,
                "retryOriginalOperation":false,"respectUserStop":true});
            operation["nextAction"] = json!(
                "Result waiting was interrupted; the operation status and retained result above remain authoritative. Respect any explicit user stop. If still authorized and the result is needed, retrieve this same operationId; do not rerun the original operation."
            );
        }
        let mut attach = vec!["tool", "workspace", "startedAt"];
        attach.extend(
            OPTIONAL
                .iter()
                .copied()
                .filter(|field| self.fields.contains(*field)),
        );
        let summary = if slot.is_some() { SUMMARY } else { &[] };
        json!({"ok":true,"sequence":sequence,"operationId":self.operation_id,
            "operation":operation,"attach":attach,"slot":slot,"summary":summary,
            "fillUpdated":!self.fields.contains("updatedAt"),"deadline":self.deadline_ms>0,"output":self.has_output})
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_result(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let query = ResultQuery::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: query.workspace.clone(),
                work_id: (!query.work_id.is_empty()).then(|| query.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    query.call(channel)
                })
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    const ID: &str = "fallback_12345678-1234-4567-89ab-123456789012";
    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    struct Source {
        facts: VecDeque<Value>,
        waits: Vec<u64>,
    }
    impl Source {
        fn new(items: Vec<Value>) -> Self {
            Self {
                facts: items.into(),
                waits: vec![],
            }
        }
    }
    impl EffectChannel for Source {
        fn started(&mut self) -> Result<(), &'static str> {
            Ok(())
        }
        fn operation_result(&mut self, wait_ms: u64) -> ActionResult {
            self.waits.push(wait_ms);
            self.facts.pop_front().ok_or(UNAVAILABLE)
        }
    }

    fn query(extra: Value, connector: bool) -> Result<ResultQuery, &'static str> {
        let mut args = json!({"action":"result","operationId":ID});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        ResultQuery::parse(
            args.as_object().unwrap(),
            ACTOR,
            BTreeSet::from(["app".to_owned()]),
            connector,
        )
    }

    pub(super) fn fact(status: &str) -> Value {
        let absent = json!({"present":false,"object":false,"truncated":false,"compacted":false});
        json!({"principal":ACTOR,"interrupted":false,"record":{
            "operationId":ID,"workspace":"app","workId":"w","noticeScope":ACTOR,
            "status":status,"phase":"running","observedMs":40001,"startedMs":1,
            "completedMs":0,"deadlineMs":50001,"revision":2,"live":false,
            "persistedCompacted":false,"isError":false,"hasOutput":true,
            "fields":["tool","workspace","workId","startedAt","timeline","private"],
            "bodies":[absent,absent,absent]
        }})
    }

    #[test]
    fn exact_id_scope_and_presence_checked_before_wait_and_after_refresh() {
        let q = query(json!({"work_id":"w"}), true).unwrap();
        for field in ["operationId", "workspace", "workId", "noticeScope"] {
            let mut foreign = fact("running");
            foreign["record"][field] = json!("other");
            let mut source = Source::new(vec![foreign.clone()]);
            assert_eq!(
                q.call(&mut source).unwrap()["errorCode"],
                "OPERATION_NOT_FOUND"
            );
            assert_eq!(source.waits, [0]);
            let mut source = Source::new(vec![fact("running"), foreign]);
            assert_eq!(
                q.call(&mut source).unwrap()["errorCode"],
                "OPERATION_NOT_FOUND"
            );
            assert_eq!(source.waits, [0, 5000]);
        }
        let mut missing = fact("running");
        missing["record"] = Value::Null;
        let mut source = Source::new(vec![missing]);
        assert_eq!(
            q.call(&mut source).unwrap()["errorCode"],
            "OPERATION_NOT_FOUND"
        );
        let mut mismatch = fact("completed");
        mismatch["principal"] = json!("foreign");
        assert_eq!(
            q.call(&mut Source::new(vec![mismatch])),
            Err("AUTHORIZATION_DENIED")
        );
        for field in ["revision", "startedMs"] {
            let mut changed = fact("completed");
            changed["record"][field] = json!(0);
            assert_eq!(
                q.call(&mut Source::new(vec![fact("running"), changed])),
                Err(UNAVAILABLE)
            );
        }
    }

    #[test]
    fn terminal_live_and_recovered_choose_only_the_correct_same_turn_slot() {
        let q = query(json!({"waitMs":25}), true).unwrap();
        for (live, slots, selected) in [
            (true, vec![0usize, 1, 2], 0),
            (false, vec![1], 1),
            (true, vec![2], 2),
        ] {
            let mut complete = fact("completed");
            complete["record"]["live"] = json!(live);
            complete["record"]["persistedCompacted"] = json!(!live);
            complete["record"]["completedMs"] = json!(201);
            for i in slots {
                complete["record"]["bodies"][i] =
                    json!({"present":true,"object":true,"truncated":false,"compacted":false});
            }
            let mut source = Source::new(vec![fact("running"), complete]);
            let plan = q.call(&mut source).unwrap();
            assert_eq!(source.waits, [0, 25]);
            assert_eq!(plan["sequence"], 2);
            assert_eq!(plan["slot"], selected);
            assert_eq!(plan["operation"]["elapsedMs"], 200);
            assert_eq!(plan["operation"]["resultTruncated"], !live);
            assert_eq!(
                plan["operation"]["resultSource"],
                if live { "live" } else { "retained" }
            );
            assert!(plan["operation"].get("pollAfterMs").is_none());
            assert!(
                plan["summary"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("stdoutOutputRef"))
            );
            assert!(
                !plan["attach"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("private"))
            );
            assert!(plan["operation"].get("result").is_none());
        }
    }

    #[test]
    fn pending_and_preinterrupted_reads_never_cancel_or_retry_the_producer() {
        let mut pending = fact("running");
        pending["record"]["noticeScope"] = json!("");
        let mut source = Source::new(vec![pending]);
        let plan = query(json!({}), false).unwrap().call(&mut source).unwrap();
        assert_eq!(source.waits, [0]);
        assert_eq!(plan["operation"]["pollAfterMs"], 10_000);
        assert_eq!(plan["operation"]["remainingMs"], 10_000);
        assert_eq!(plan["operation"]["resultAvailable"], false);
        assert!(plan["slot"].is_null());
        let mut stop = fact("running");
        stop["interrupted"] = json!(true);
        stop["record"]["phase"] = json!("reconciling");
        for turns in [vec![stop.clone()], vec![fact("running"), stop]] {
            let mut source = Source::new(turns);
            let plan = query(json!({}), true).unwrap().call(&mut source).unwrap();
            assert_eq!(plan["operation"]["pollAfterMs"], 1000);
            assert_eq!(plan["operation"]["retrievalInterrupted"], true);
            assert_eq!(
                plan["operation"]["recovery"]["retryOriginalOperation"],
                false
            );
            assert_eq!(plan["operation"]["recovery"]["respectUserStop"], true);
        }
    }

    #[test]
    fn only_public_result_arguments_can_enter_the_owner() {
        for bad in [
            json!({"waitMs":5001}),
            json!({"waitMs":-1}),
            json!({"operationId":"fallback_short"}),
            json!({"workspace":"foreign"}),
            json!({"slot":1}),
            json!({"record":{}}),
            json!({"maxResponseBytes":524289}),
            json!({"work_id":"w","independent":true}),
        ] {
            assert!(query(bad, true).is_err());
        }
    }
}
