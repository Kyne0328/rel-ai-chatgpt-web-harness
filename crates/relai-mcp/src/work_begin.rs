//! Installed Work Begin decides a one-use creation/recovery policy. Rust never
//! opens a second write connection. The host retains the existing principal-
//! and conversation-scoped lookup, reservation, tracker and sealed writer.
use crate::{
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
    work_plan::Step,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const DENIED: &str = "AUTHORIZATION_DENIED";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
    action: String,
    work_id: String,
    workspace: String,
    owner: String,
    epoch: String,
    mode: Option<String>,
    goal: Option<bool>,
    strategy: Option<String>,
    monitor_options: bool,
    conversation: bool,
    title: Option<Vec<u16>>,
    objective: Vec<u16>,
    steps: Option<Vec<Step>>,
}

impl Begin {
    fn parse(
        args: Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
    ) -> Result<Self, &'static str> {
        let turn: Self = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        let id = turn.work_id.as_bytes();
        let valid_id = id.len() == 36
            && id[14] == b'4'
            && matches!(id[19], b'8' | b'9' | b'a' | b'b')
            && id.iter().enumerate().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *c == b'-'
                } else {
                    c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
                }
            });
        if turn.action != "begin"
            || !valid_id
            || turn
                .epoch
                .parse::<u64>()
                .ok()
                .is_none_or(|n| n > (1u64 << 53) - 1 || n.to_string() != turn.epoch)
            || turn.title.as_ref().is_some_and(|text| text.len() > 200)
            || turn.objective.len() > 1000
            || turn.steps.as_ref().is_some_and(|steps| {
                !(1..=50).contains(&steps.len()) || !steps.iter().all(Step::valid)
            })
        {
            return Err(INVALID);
        }
        if turn.owner != principal
            || !relai_work::read_authority::fingerprint_valid(principal)
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
        {
            return Err(DENIED);
        }
        Ok(turn)
    }

    fn decide(self) -> ActionResult {
        let mode = self.mode.as_deref().unwrap_or("normal");
        let strategy = match mode {
            "normal"
                if self.goal != Some(true) && !self.monitor_options && self.strategy.is_none() =>
            {
                None
            }
            "goal" | "loop"
                if self.goal != Some(false) && (self.goal != Some(true) || mode == "goal") =>
            {
                Some(match self.strategy.as_deref() {
                    Some(value @ ("fixed" | "adaptive")) => value,
                    None if self.goal == Some(true) => "fixed",
                    None => "adaptive",
                    _ => return Err(INVALID),
                })
            }
            _ => return Err(INVALID),
        };
        let reusable = self.conversation
            && (!self.objective.is_empty()
                || self.title.as_ref().is_some_and(|text| !text.is_empty()));
        let default = self.steps.is_none();
        let steps = if let Some(steps) = self.steps {
            Step::ordered(steps)
        } else {
            // Inputs were trimmed by the public JS display boundary. Bound
            // UTF-16 units here (a slice may end in an unpaired surrogate).
            let mut title = self.title.unwrap_or_else(|| self.objective.clone());
            if title.is_empty() {
                title = "Complete requested work".encode_utf16().collect();
            }
            title.truncate(300);
            let mut detail = self.objective;
            if detail == title {
                detail.clear();
            }
            detail.truncate(500);
            vec![Step::initial(title, detail)]
        };
        Ok(json!({
            "ok":true, "work_id":self.work_id, "owner":self.owner, "epoch":self.epoch,
            "workspace":self.workspace, "mode":mode, "strategy":strategy,
            "reuse":reusable, "seed":default, "steps":steps
        }))
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_begin(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let turn = Begin::parse(args, principal, &aliases)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: turn.workspace.clone(),
                work_id: Some(turn.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    turn.decide()
                })
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    fn args() -> Value {
        json!({"action":"begin","owner":ACTOR,"epoch":"0","workspace":"",
          "work_id":"a60d43cf-fe37-49c6-afc2-2ecaf416fbed","objective":[],
          "conversation":false,"monitor_options":false})
    }
    fn decide(args: Value) -> ActionResult {
        Begin::parse(args.as_object().unwrap().clone(), ACTOR, &BTreeSet::new())?.decide()
    }
    #[test]
    fn initial_seed_preserves_utf16_and_zero_project() {
        let mut input = args();
        let plain = decide(input.clone()).unwrap();
        assert_eq!(plain["workspace"], "");
        assert_eq!(plain["mode"], "normal");
        assert_eq!(plain["reuse"], false);
        assert_eq!(
            plain["steps"][0]["title"],
            json!("Complete requested work".encode_utf16().collect::<Vec<_>>())
        );
        let mut units = vec![97u16; 299];
        units.extend([0xd83d, 0xde00]);
        input["objective"] = json!(units);
        input["conversation"] = json!(true);
        let body = decide(input).unwrap();
        assert_eq!(body["steps"][0]["title"], json!(&units[..300]));
        assert_eq!(body["steps"][0]["detail"], json!(units));
        assert_eq!(body["reuse"], true);
    }
    #[test]
    fn preserves_order_and_original_indices_to_the_public_limit() {
        let mut input = args();
        let step = json!({"id":[],"title":[97],"detail":[],"status":"pending"});
        input["steps"] = json!(vec![step.clone(); 50]);
        input["steps"][0]["title"] = json!([]);
        let body = decide(input.clone()).unwrap();
        let result = body["steps"].as_array().unwrap();
        assert_eq!(result.len(), 49);
        assert_eq!(
            result[0]["id"],
            json!("step-2".encode_utf16().collect::<Vec<_>>())
        );
        assert_eq!(
            result[48]["id"],
            json!("step-50".encode_utf16().collect::<Vec<_>>())
        );
        input["steps"].as_array_mut().unwrap().push(step);
        assert_eq!(decide(input), Err(INVALID));
    }
    #[test]
    fn explicit_monitoring_and_admission_are_required() {
        let mut input = args();
        input["monitor_options"] = json!(true);
        assert_eq!(decide(input.clone()), Err(INVALID));
        input["mode"] = json!("loop");
        assert_eq!(decide(input.clone()).unwrap()["strategy"], "adaptive");
        input["goal"] = json!(true);
        assert_eq!(decide(input.clone()), Err(INVALID));
        input["mode"] = json!("goal");
        assert_eq!(decide(input.clone()).unwrap()["strategy"], "fixed");
        input["strategy"] = json!("adaptive");
        assert_eq!(decide(input.clone()).unwrap()["strategy"], "adaptive");
        for (key, value, expected) in [
            ("owner", "other", DENIED),
            ("workspace", "other", DENIED),
            ("work_id", "client", INVALID),
            ("epoch", "01", INVALID),
        ] {
            let mut bad = input.clone();
            bad[key] = json!(value);
            assert_eq!(decide(bad), Err(expected));
        }
    }
}
