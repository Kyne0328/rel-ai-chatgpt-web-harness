//! Installed relai_work:status runs *inside* the host's existing authorized
//! observation. The host owns activation and producer durability. Its opaque
//! attachments stay request-local; this owner selects the mode, exact operation,
//! summary-only page, result slot, cursor and allowed workspace inspection.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    record: Record,
    started_at: String,
    member: bool,
    // Host ICU collation order for equal-timestamp operation IDs.
    order: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    id: String,
    owner: String,
    workspace: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Batch {
    principal: String,
    task: Option<Task>,
    background_mode: bool,
    more: bool,
    rows: Vec<Row>,
}

struct StatusQuery {
    scope: ResultQuery,
    compact: bool,
    include_result: bool,
    limit: usize,
    cursor: String,
}

impl StatusQuery {
    fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("status")
            || args.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "action"
                        | "operationId"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "includeResult"
                        | "operationLimit"
                        | "operationCursor"
                        | "maxResponseBytes"
                        | "maxBytes"
                        | "detail"
                )
            })
            || args.get("maxBytes").is_some_and(|n| {
                !n.as_f64()
                    .is_some_and(|n| (1000.0..=5_242_880.0).contains(&n))
            })
        {
            return Err(INVALID);
        }
        let full = match args.get("detail").map(Value::as_str) {
            Some(Some("full")) => true,
            None | Some(Some("compact")) => false,
            _ => return Err(INVALID),
        };
        let include_result = args
            .get("includeResult")
            .map_or(Ok(true), |v| v.as_bool().ok_or(INVALID))?;
        let limit = args.get("operationLimit").map_or(Ok(10), |v| {
            v.as_u64().filter(|n| (1..=50).contains(n)).ok_or(INVALID)
        })?;
        let cursor = args.get("operationCursor").map_or(Ok(""), |v| {
            v.as_str()
                .filter(|v| v.encode_utf16().count() <= 1024)
                .ok_or(INVALID)
        })?;
        let scope = ResultQuery::receipt_scope(args, principal, aliases, connector, true)?;
        Ok(Self {
            scope,
            compact: connector && !full,
            include_result,
            limit: limit as usize,
            cursor: cursor.to_owned(),
        })
    }

    fn accepts(&self, batch: &Batch) -> bool {
        let scope = &self.scope;
        batch.principal == scope.principal
            && match &batch.task {
                None => scope.work_id.is_empty(),
                Some(task) => {
                    !scope.work_id.is_empty()
                        && task.id == scope.work_id
                        && task.workspace == scope.workspace
                        && task.owner == scope.principal
                }
            }
    }

    fn call(&self, channel: &mut dyn EffectChannel) -> ActionResult {
        let mut sequence = 0;
        let mut ids = BTreeSet::new();
        let mut orders = BTreeSet::new();
        let mut rows = Vec::new();
        let mut background = None;
        let scope = &self.scope;
        loop {
            if sequence == 32 {
                return Err(UNAVAILABLE);
            }
            sequence += 1;
            let batch: Batch =
                serde_json::from_value(channel.operation_status()?).map_err(|_| UNAVAILABLE)?;
            if !self.accepts(&batch) {
                return Err("AUTHORIZATION_DENIED");
            }
            if batch.rows.len() > 8
                || (batch.more && batch.rows.len() != 8)
                || (sequence > 1 && batch.rows.is_empty())
                || background
                    .replace(batch.background_mode)
                    .is_some_and(|old| old != batch.background_mode)
            {
                return Err(UNAVAILABLE);
            }
            for row in batch.rows {
                let record = &row.record;
                if !ids.insert(record.operation_id.clone())
                    || !orders.insert(row.order)
                    || row.order >= 256
                    || row.started_at.is_empty()
                    || row.started_at.len() > 96
                    || (!row.member && record.operation_id != scope.operation_id)
                    || (row.member && scope.work_id.is_empty())
                {
                    return Err(UNAVAILABLE);
                }
                if scope.permits(record) {
                    rows.push(row);
                }
            }
            if !batch.more {
                break;
            }
        }
        if orders.last().is_some_and(|rank| *rank >= orders.len()) {
            return Err(UNAVAILABLE);
        }
        let explicit = !scope.operation_id.is_empty();
        let selected = if explicit {
            rows.iter()
                .find(|r| r.record.operation_id == scope.operation_id)
        } else {
            rows.iter()
                .rev()
                .find(|r| r.record.status == "running")
                .or_else(|| rows.last())
        };
        if explicit && selected.is_none() {
            return Ok(scope.missing(sequence));
        }
        let operation = selected.map(|row| {
            let mut plan = row.record.plan(sequence, false);
            plan["includeBody"] = json!(explicit && self.include_result);
            plan
        });
        let mut page = Value::Null;
        if !scope.work_id.is_empty() {
            let cursor = if self.cursor.is_empty() {
                None
            } else if let Some(pair) = decode_cursor(&self.cursor) {
                Some(pair)
            } else {
                return Ok(
                    json!({"ok":false, "sequence":sequence, "errorCode":"INVALID_OPERATION_CURSOR"}),
                );
            };
            rows.retain(|row| {
                row.member
                    && cursor.as_ref().is_none_or(|(at, id)| {
                        &row.started_at < at
                            || (&row.started_at == at && &row.record.operation_id > id)
                    })
            });
            rows.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(a.order.cmp(&b.order)));
            let has_more = rows.len() > self.limit;
            let mut operations = Vec::new();
            for row in rows.iter().take(self.limit) {
                let mut plan = row.record.plan(sequence, false);
                let key = serde_json::to_vec(&(&row.started_at, &row.record.operation_id))
                    .map_err(|_| UNAVAILABLE)?;
                plan["cursor"] = json!(URL_SAFE_NO_PAD.encode(key));
                operations.push(plan);
            }
            page = json!({"cursor":operations.last().map(|p| &p["cursor"]),
                "operations":operations,"hasMore":has_more});
        }
        Ok(
            json!({"ok":true,"sequence":sequence,"local":!scope.connector,
            "compact":self.compact,"aliasOnly":self.compact || background == Some(true),
            "operation":operation,"page":page}),
        )
    }
}

fn decode_cursor(text: &str) -> Option<(String, String)> {
    // Node accepts padded and standard-alphabet Base64 as well as base64url.
    let encoded = text
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()
}

impl LiveReadProfile {
    pub fn prepare_installed_status(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let query = StatusQuery::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: query.scope.workspace.clone(),
                work_id: (!query.scope.work_id.is_empty()).then(|| query.scope.work_id.clone()),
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

    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const A: &str = "fallback_12345678-1234-4567-89ab-123456789012";
    const B: &str = "fallback_22345678-1234-4567-89ab-123456789012";

    struct Source(VecDeque<Value>);
    impl EffectChannel for Source {
        fn started(&mut self) -> Result<(), &'static str> {
            Ok(())
        }
        fn operation_status(&mut self) -> ActionResult {
            self.0.pop_front().ok_or(UNAVAILABLE)
        }
    }

    fn query(extra: Value, connector: bool) -> Result<StatusQuery, &'static str> {
        let mut args = json!({"action":"status"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        StatusQuery::parse(
            args.as_object().unwrap(),
            ACTOR,
            BTreeSet::from(["app".to_owned()]),
            connector,
        )
    }

    fn batch() -> Value {
        let mut done = super::super::tests::fact("completed")["record"].clone();
        done["operationId"] = json!(B);
        done["bodies"][1] =
            json!({"present":true,"object":true,"truncated":false,"compacted":false});
        json!({"principal":ACTOR,"backgroundMode":false,"more":false,
        "task":{"id":"w","owner":ACTOR,"workspace":"app"},
        "rows":[
            {"member":true,"order":0,"startedAt":"2026-12-13T04:00:00Z","record":super::super::tests::fact("running")["record"]},
            {"member":true,"order":1,"startedAt":"2026-12-13T04:01:00Z","record":done}
        ]})
    }
    fn ask(q: StatusQuery, batch: Value) -> ActionResult {
        q.call(&mut Source(VecDeque::from([batch])))
    }

    #[test]
    fn status_selects_running_operation_but_pages_all_receipts_without_bodies() {
        let mut args = json!({"work_id":"w","workspace":"app","operationLimit":1});
        let first = ask(query(args.clone(), true).unwrap(), batch()).unwrap();
        assert_eq!(first["operation"]["operationId"], A);
        assert_eq!(first["operation"]["includeBody"], false);
        assert_eq!(first["page"]["operations"][0]["operationId"], B);
        assert!(first["page"]["operations"][0].get("includeBody").is_none());
        assert_eq!(first["page"]["hasMore"], true);
        assert_eq!(first["aliasOnly"], true);
        args["operationCursor"] = first["page"]["cursor"].clone();
        args["operationId"] = json!(B);
        args["detail"] = json!("full");
        let second = ask(query(args.clone(), true).unwrap(), batch()).unwrap();
        assert_eq!(second["page"]["operations"][0]["operationId"], A);
        assert_eq!(second["page"]["hasMore"], false);
        assert_eq!(second["operation"]["operationId"], B);
        assert_eq!(second["operation"]["includeBody"], true);
        assert_eq!(second["operation"]["slot"], 1);
        assert_eq!(second["aliasOnly"], false);
        args["includeResult"] = json!(false);
        let receipt = ask(query(args.clone(), false).unwrap(), batch()).unwrap();
        assert_eq!(receipt["local"], true);
        assert_eq!(receipt["operation"]["includeBody"], false);
        args["operationCursor"] = json!("invalid");
        assert_eq!(
            ask(query(args, true).unwrap(), batch()).unwrap()["errorCode"],
            "INVALID_OPERATION_CURSOR"
        );
    }

    #[test]
    fn status_rejects_mismatched_actor_work_and_non_status_inputs() {
        let args = json!({"work_id":"w","workspace":"app","operationId":B});
        for key in ["owner", "id", "workspace"] {
            let mut denied = batch();
            denied["task"][key] = json!("other");
            assert_eq!(
                ask(query(args.clone(), true).unwrap(), denied),
                Err("AUTHORIZATION_DENIED")
            );
        }
        let mut foreign = batch();
        foreign["rows"][1]["record"]["noticeScope"] = json!("foreign");
        assert_eq!(
            ask(query(args, true).unwrap(), foreign).unwrap()["errorCode"],
            "OPERATION_NOT_FOUND"
        );
        for bad in [
            json!({"waitMs":1}),
            json!({"operationLimit":51}),
            json!({"includeResult":1}),
            json!({"detail":"unknown"}),
            json!({"operationId":""}),
            json!({"work_id":"w","independent":true}),
        ] {
            assert!(query(bad, true).is_err());
        }
    }

    #[test]
    fn status_keeps_taskless_and_projectless_observations_distinct() {
        let mut empty = batch();
        empty["task"] = Value::Null;
        empty["rows"] = json!([]);
        let taskless = ask(query(json!({}), true).unwrap(), empty.clone()).unwrap();
        assert!(taskless["operation"].is_null() && taskless["page"].is_null());
        empty["task"] = json!({"id":"w","owner":ACTOR,"workspace":""});
        let projectless = ask(query(json!({"work_id":"w"}), true).unwrap(), empty).unwrap();
        assert_eq!(
            projectless["page"],
            json!({"operations":[],"hasMore":false,"cursor":null})
        );
    }
}
