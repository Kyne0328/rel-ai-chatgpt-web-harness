//! Batch coordinates one admitted Computer turn, never a new queue or Work
//! lease. Only action names and the presence of inheritable fields cross
//! this channel. The original arguments, results and error strings stay in
//! single-use slots on the host; the child cannot manufacture any input.
use super::{ActionResult, VERSION};
use crate::frames::write_stdio_reply;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

const FAIL: &str = "NATIVE_COMPUTER_BATCH_UNAVAILABLE";
const MAX_FRAME: u64 = 4096;
const MAX_STEPS: usize = 20;
const FIELDS: u8 = 0x7f;
const OUTCOME_UNKNOWN: &str = "Native input may already have taken effect. Inspect the app before retrying. Any remaining batch steps were skipped.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply<T> {
    version: u8,
    request_id: String,
    computer_batch: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    parent: u8,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    action: String,
    fields: u8,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Outcome {
    Completed {
        ordinal: usize,
    },
    Failed {
        ordinal: usize,
    },
    Unknown {
        ordinal: usize,
        terminated: Option<bool>,
    },
}

fn turn<T: DeserializeOwned>(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    request: Value,
) -> Result<T, &'static str> {
    let frame = json!({"version":VERSION,"requestId":id,"computerBatchRequest":request});
    if !write_stdio_reply(output, &frame, true).map_err(|_| FAIL)? {
        return Err(FAIL);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| FAIL)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(FAIL);
    }
    let reply: Reply<T> = serde_json::from_slice(&bytes).map_err(|_| FAIL)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(FAIL);
    }
    Ok(reply.computer_batch)
}

fn prohibited(action: &str) -> bool {
    matches!(
        action,
        "batch" | "status" | "stop" | "approve_app" | "revoke_app"
    )
}

// Before an input-capable turn, seal the only uncertainty projection the
// host may use if cancellation tears down the channel during native input.
// The host can recover already-confirmed slots, never execute another step.
fn step_request(plan: &Plan, ordinal: usize, step: &Step) -> Value {
    let mut request = json!({
        "phase":"step","ordinal":ordinal,"action":step.action,
        "inherit":plan.parent & !step.fields
    });
    if !matches!(
        step.action.as_str(),
        "displays" | "observe" | "screenshot" | "wait_for_change" | "wait_for_stable"
    ) {
        let mut rows: Vec<Value> = (0..ordinal).map(|i| json!(i)).collect();
        rows.push(json!("unknown"));
        rows.resize(plan.steps.len(), json!("skipped"));
        request["onUnknown"] = json!({
            "ok":false, "action":"batch", "platform":"linux", "failed":true,
            "mutationUnknown":true, "error":OUTCOME_UNKNOWN,
            "count":rows.len(), "results":rows
        });
    }
    request
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    let plan: Plan = turn(input, output, id, json!({"phase":"plan"}))?;
    if !(1..=MAX_STEPS).contains(&plan.steps.len())
        || plan.parent & 1 == 0
        || plan.parent > FIELDS
        || plan.steps.iter().any(|s| {
            s.fields > FIELDS
                || !(prohibited(&s.action)
                    || matches!(
                        s.action.as_str(),
                        "displays"
                            | "observe"
                            | "activate"
                            | "set_value"
                            | "screenshot"
                            | "wait_for_change"
                            | "wait_for_stable"
                            | "move"
                            | "click"
                            | "double_click"
                            | "right_click"
                            | "drag"
                            | "scroll"
                            | "type"
                            | "key"
                            | "hotkey"
                    ))
        })
    {
        return Err(FAIL);
    }
    let mut results = Vec::with_capacity(plan.steps.len());
    let mut failed = false;
    let mut unknown = false;
    for (ordinal, step) in plan.steps.iter().enumerate() {
        let mut error = json!({"ok":false,"workspace":alias,"platform":"linux","ordinal":ordinal});
        if failed {
            error["executed"] = json!(false);
            error["skipped"] = json!(true);
        } else if prohibited(&step.action) {
            failed = true;
            error["executed"] = json!(false);
            error["error"] = json!(format!(
                "batch does not support nested '{}' actions.",
                step.action
            ));
        } else {
            let outcome: Outcome = turn(input, output, id, step_request(&plan, ordinal, step))?;
            match outcome {
                Outcome::Completed { ordinal: i } if i == ordinal => {
                    results.push(json!({"slot":ordinal}));
                    continue;
                }
                Outcome::Failed { ordinal: i } if i == ordinal => {
                    error["executed"] = json!(false);
                }
                Outcome::Unknown {
                    ordinal: i,
                    terminated,
                } if i == ordinal => {
                    unknown = true;
                    error["mutationUnknown"] = json!(true);
                    if let Some(value) = terminated {
                        error["terminationConfirmed"] = json!(value);
                    }
                }
                _ => return Err(FAIL),
            }
            failed = true;
        }
        results.push(error);
    }
    let mut body = json!({"ok":!unknown,"action":"batch","workspace":alias,"platform":"linux",
        "count":results.len(),"failed":failed,"results":results});
    if unknown {
        body["mutationUnknown"] = json!(true);
        body["error"] = json!(OUTCOME_UNKNOWN);
    } else {
        body["executed"] = json!(!failed);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn exercise(turns: Vec<Value>) -> (ActionResult, Vec<Value>) {
        let mut input = Vec::new();
        for event in turns {
            let reply = json!({"version":VERSION,"requestId":"id","computerBatch":event});
            input.extend_from_slice(reply.to_string().as_bytes());
            input.push(b'\n');
        }
        let mut output = Vec::new();
        let body = run(&mut Cursor::new(input), &mut output, "id", "ws");
        let requests = output
            .split(|b| *b == b'\n')
            .filter(|row| !row.is_empty())
            .map(|row| {
                serde_json::from_slice::<Value>(row).unwrap()["computerBatchRequest"].clone()
            })
            .collect();
        (body, requests)
    }

    #[test]
    fn batch_inherits_only_missing_fields_and_never_sends_forbidden_or_skipped_slots() {
        for action in ["batch", "stop", "status", "approve_app", "revoke_app"] {
            let (body, calls) = exercise(vec![
                json!({"parent":127,"steps":[{"action":"displays","fields":65},
                    {"action":action,"fields":0},{"action":"key","fields":0}]}),
                json!({"kind":"completed","ordinal":0}),
            ]);
            let body = body.unwrap();
            assert_eq!(
                calls,
                vec![
                    json!({"phase":"plan"}),
                    json!({"phase":"step","ordinal":0,
                "action":"displays","inherit":62})
                ]
            );
            assert_eq!(body["results"][0], json!({"slot":0}));
            assert_eq!(
                body["results"][1]["error"],
                format!("batch does not support nested '{action}' actions.")
            );
            assert_eq!(body["results"][2]["skipped"], true);
            assert_eq!(body["ok"], true);
            assert_eq!(body["executed"], false);
            assert_eq!(body["failed"], true);
        }
    }

    #[test]
    fn batch_keeps_native_uncertainty_and_validates_every_ack_before_continuing() {
        let plan = json!({"parent":1,"steps":[{"action":"activate","fields":1},{"action":"move","fields":0}]});
        for (kind, unknown) in [("failed", false), ("unknown", true)] {
            let mut event = json!({"kind":kind,"ordinal":0});
            if unknown {
                event["terminated"] = json!(false);
            }
            let (body, calls) = exercise(vec![plan.clone(), event]);
            let body = body.unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(body["ok"], !unknown);
            assert_eq!(body["results"][1]["skipped"], true);
            assert_eq!(body.get("executed").is_none(), unknown);
            if unknown {
                assert_eq!(body["error"], OUTCOME_UNKNOWN);
                assert_eq!(body["results"][0]["terminationConfirmed"], false);
                assert!(body["results"][0].get("executed").is_none());
            }
        }
        for event in [
            json!({"kind":"completed","ordinal":1}),
            json!({"kind":"completed","ordinal":0,"extra":1}),
        ] {
            assert!(exercise(vec![plan.clone(), event]).0.is_err());
        }
        let (body, calls) = exercise(vec![
            plan,
            json!({"kind":"completed","ordinal":0}),
            json!({"kind":"completed","ordinal":1}),
        ]);
        assert_eq!(calls.len(), 3);
        assert_eq!(body.unwrap()["results"], json!([{"slot":0},{"slot":1}]));
    }

    #[test]
    fn batch_prepares_exact_interruption_slots_before_input_and_never_replays() {
        let mut steps = vec![json!({"action":"activate","fields":0}); MAX_STEPS];
        steps[0] = json!({"action":"displays","fields":1});
        let (result, requests) = exercise(vec![
            json!({"parent":127,"steps":steps}),
            json!({"kind":"completed","ordinal":0}),
        ]);
        assert!(result.is_err()); // No ACK, not an ordinary completion.
        assert_eq!(requests.len(), 3);
        assert!(requests[1].get("onUnknown").is_none());
        let body = &requests[2]["onUnknown"];
        assert_eq!(body["ok"], false);
        assert_eq!(body["mutationUnknown"], true);
        assert!(body.get("executed").is_none());
        assert_eq!(body["error"], OUTCOME_UNKNOWN);
        let rows = body["results"].as_array().unwrap();
        assert_eq!(rows.len(), MAX_STEPS);
        assert_eq!(rows[0], 0);
        assert_eq!(rows[1], "unknown");
        assert!(rows[2..].iter().all(|row| row == "skipped"));
        let wire = json!({"version":VERSION,"requestId":"a".repeat(36),
            "computerBatchRequest":requests[2]});
        assert!(wire.to_string().len() < 1024);
    }

    #[test]
    fn batch_rejects_malformed_or_oversize_plans_before_any_step() {
        for plan in [
            json!({"parent":1,"steps":[]}),
            json!({"parent":1,"steps":vec![json!({"action":"displays","fields":0});21]}),
            json!({"parent":1,"steps":[{"action":"key","fields":128}]}),
            json!({"parent":1,"steps":[{"action":"key","fields":0},{"action":"other","fields":0}]}),
            json!({"parent":1,"steps":[{"action":"type","fields":0,"text":"x".repeat(5000)}]}),
        ] {
            let (body, calls) = exercise(vec![plan]);
            assert!(body.is_err());
            assert_eq!(calls.len(), 1);
        }
    }
}
