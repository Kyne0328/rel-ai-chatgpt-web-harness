//! Installed Edit owns public form selection, the per-entry write recipe,
//! automatic staging, payload transitions, mutation classification and post
//! policy. Never move edit text, environment values, file handles, native file
//! references or recovery snapshots across the private protocol.
use super::{LiveReadProfile, PreparePolicy, ReadTarget, effect::leased_work_stamp};
use crate::installed_action_protocol::{
    ActionResult, EffectChannel, InstalledAction, InstalledPreparedAction, InstalledPreparedScope,
    WorkPhase,
};
use relai_read_action::profile_is_exclusive_to_service;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, os::unix::fs::MetadataExt};

const FAILED: &str = "EDIT_OWNER_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const HINT: &str = "Use exactly one public edit form: { semantic:{ action:\"rename\", path, line, column, newName } } for language-server rename, { symbolEdit:{ action, symbol, content, path? } } for an indexed structural symbol edit, { path, content } for a complete text file, { path, file } for a native ChatGPT file, { path, oldText, newText } or { path, replacements } for exact replacement, { updateText } for a patch, { edits } for an atomic batch, or { envAction, ... } for secret-safe environment work.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Shape {
    fields: Vec<String>,
    stage: Option<String>,
    env: bool,
    rename: bool,
    symbol: bool,
    path: bool,
    old: bool,
    dry_run: bool,
    run_checks: bool,
    return_diff: bool,
}

fn hint(message: &str) -> String {
    format!("{message} {HINT}")
}

impl Shape {
    fn select(&self, direct: bool) -> Result<&'static str, String> {
        // This is a closed set of field names, never request values.
        let allowed = [
            "envAction",
            "stage",
            "semantic",
            "symbolEdit",
            "edits",
            "updateText",
            "content",
            "file",
            "writeId",
            "oldText",
            "newText",
            "replacements",
            "occurrence",
        ];
        if self.fields.len() > allowed.len()
            || self
                .fields
                .iter()
                .any(|name| !allowed.contains(&name.as_str()))
            || self.fields.iter().collect::<BTreeSet<_>>().len() != self.fields.len()
        {
            return Err(FAILED.into());
        }
        let has = |key: &str| self.fields.iter().any(|name| name == key);
        let exact = ["oldText", "newText", "replacements", "occurrence"]
            .iter()
            .any(|key| has(key));
        let (file, content, patch, batch, symbol, semantic) = (
            has("file"),
            has("content"),
            has("updateText"),
            has("edits"),
            has("symbolEdit"),
            has("semantic"),
        );
        if direct
            && (patch
                || semantic
                || symbol
                || self.stage.is_some()
                || has("writeId")
                || self.run_checks
                || self.return_diff)
        {
            return Err("DIRECT_FILESYSTEM_REPOSITORY_FEATURE_REQUIRED".into());
        }
        if self.env {
            if self.stage.is_some()
                || semantic
                || symbol
                || batch
                || patch
                || content
                || file
                || exact
                || has("writeId")
            {
                return Err(hint(
                    "relai_edit envAction cannot be combined with another edit form.",
                ));
            }
            return Ok("environment");
        }
        if let Some(stage) = self.stage.as_deref() {
            if semantic || symbol || batch || file || exact || has("envAction") {
                return Err(hint(
                    "relai_edit staged operations cannot be combined with exact, batch, or environment fields.",
                ));
            }
            match stage {
                "start"|"append" if patch==content => return Err(format!("relai_edit stage='{stage}' requires exactly one of content or updateText.")),
                "commit"|"abort" if patch || content => return Err(format!("relai_edit stage='{stage}' does not accept content or updateText; pass only writeId or path to identify the staged edit.")),
                "start" if content && !self.path => return Err("relai_edit stage='start' requires path when staging complete-file content.".into()),
                "start"|"append"|"abort" if self.dry_run => return Err("Staged payload start, append, and abort do not support dryRun. No payload was changed.".into()),
                "start"|"append"|"commit"|"abort" => return Ok("stage"),
                _=>return Err("relai_edit stage must be one of: start, append, commit, abort.".into()),
            }
        }
        if has("envAction") {
            return Err(hint(
                "relai_edit envAction must be a non-empty supported action.",
            ));
        }
        if semantic {
            if symbol || batch || patch || content || file || exact || has("writeId") {
                return Err(hint(
                    "relai_edit semantic rename cannot be combined with another edit form.",
                ));
            }
            return if self.rename {
                Ok("semantic")
            } else {
                Err("relai_edit semantic currently supports only { action:\"rename\", path, line, column, newName }.".into())
            };
        }
        if symbol {
            if batch || patch || content || file || exact || has("writeId") {
                return Err(hint(
                    "relai_edit symbolEdit cannot be combined with another edit form.",
                ));
            }
            return if self.symbol {
                Ok("symbol")
            } else {
                Err("relai_edit symbolEdit must be an object.".into())
            };
        }
        if has("writeId") {
            return Err(hint("relai_edit writeId is valid only with stage."));
        }
        match [file, content, patch, batch, exact]
            .into_iter()
            .filter(|x| *x)
            .count()
        {
            0 => {
                return Err(hint(
                    "relai_edit received no primary edit forms and must provide one of them.",
                ));
            }
            1 => (),
            _ => {
                return Err(hint(
                    "relai_edit received ambiguous, conflicting primary edit forms.",
                ));
            }
        }
        if batch {
            return Ok("batch");
        }
        if patch {
            return Ok("patch");
        }
        if !self.path {
            return Err(hint(
                "relai_edit path is required for complete content and exact replacement forms.",
            ));
        }
        if file {
            return Ok("artifact");
        }
        if content {
            return Ok("content");
        }
        if has("replacements") {
            if has("oldText") || has("newText") || has("occurrence") {
                return Err("relai_edit exact replacement accepts oldText+newText+occurrence OR replacements:[...], not both.".into());
            }
        } else if !has("oldText") || !has("newText") {
            return Err("relai_edit exact replacement requires both oldText and newText.".into());
        } else if !self.old {
            return Err("relai_edit oldText must be a non-empty string. Use content for a complete file replacement.".into());
        }
        Ok("exact")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    bytes: Option<u64>,
    lines: usize,
    old: bool,
    scalar: bool,
    replacements: Option<usize>,
}

impl Entry {
    fn operation(&self) -> &'static str {
        if self.old || self.replacements.is_some_and(|n| n != 0) {
            "replace"
        } else if self.bytes.is_some_and(|bytes| bytes > 8000) || self.lines > 180 {
            "write:staged"
        } else {
            "write"
        }
    }
}

#[derive(Deserialize, PartialEq, Eq)]
enum PatchFormat {
    #[serde(rename = "unified-diff")]
    Unified,
    #[serde(rename = "openai-patch")]
    Structured,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Prepared {
    rows: Vec<Entry>,
    input_bytes: u64,
    payload_patch: Option<bool>,
    patch_format: Option<PatchFormat>,
}

impl Prepared {
    fn plan(&self, form: &str, shape: &Shape) -> Result<Value, String> {
        let batch = matches!(form, "batch" | "semantic");
        if batch {
            if self.rows.is_empty() {
                return Err("relai_edit edits must contain at least one structured edit.".into());
            }
            if self.rows.len() > 100 {
                return Err("relai_edit accepts at most 100 structured batch edits. Keep a larger repository-wide change together as one updateText patch when it fits the request limit; otherwise split it at a coherent file or feature boundary.".into());
            }
            if self.input_bytes > 8388608 {
                return Err(format!(
                    "relai_edit structured batch input is {} bytes; max is 8388608. Keep a repository-wide change together as updateText when it fits the request limit; otherwise split it at a coherent file or feature boundary.",
                    self.input_bytes
                ));
            }
            if self.rows.iter().fold(0usize, |sum, row| {
                sum.saturating_add(row.replacements.unwrap_or(usize::from(row.scalar)))
            }) > 500
            {
                return Err("relai_edit structured batches accept at most 500 total replacement operations.".into());
            }
        } else if self.rows.len() != usize::from(matches!(form, "content" | "exact")) {
            return Err(FAILED.into());
        }
        let wants_patch = shape.fields.iter().any(|field| field == "updateText");
        let patch = match shape.stage.as_deref() {
            Some("start") if self.payload_patch.is_none() => wants_patch,
            Some("append" | "commit" | "abort") if self.payload_patch.is_some() => {
                let patch = self.payload_patch == Some(true);
                if shape.stage.as_deref() == Some("append") && patch != wants_patch {
                    return Err(if patch {"Staged payload is a patch, not a full-file write. Append updateText instead."}else{"Staged payload is a full-file write, not a patch. Append content instead."}.into());
                }
                patch
            }
            None if self.payload_patch.is_none() => false,
            _ => return Err(FAILED.into()),
        };
        let recipes: Vec<_> = self.rows.iter().map(Entry::operation).collect();
        Ok(
            json!({"form":form,"recipes":recipes,"stage":shape.stage,"patch":patch,"dryRun":shape.dry_run}),
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Outcome {
    ok: bool,
    mutation_effect: Option<String>,
    changed: bool,
}
fn reject(channel: &mut dyn EffectChannel, error: String) -> ActionResult {
    // Never echo request text in the refusal. The host projects the fixed
    // contract error and cannot be asked to execute after this final turn.
    channel.diff_probe(json!({"step":"summaries","reject":error}))?;
    Err(INVALID)
}
fn run(
    channel: &mut dyn EffectChannel,
    alias: &str,
    root: &str,
    work_id: Option<&str>,
    direct: bool,
    coordinator: &str,
    clear_revision: Option<u64>,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
) -> ActionResult {
    let shape: Shape = serde_json::from_value(channel.diff_probe(json!({
        "step":"editOpen","alias":alias,"root":root,"workId":work_id,"direct":direct,
        "coordinator":coordinator,"clearRevision":clear_revision
    }))?)
    .map_err(|_| FAILED)?;
    let form = match shape.select(direct) {
        Ok(form) => form,
        Err(error) => return reject(channel, error),
    };
    let prepared: Prepared = serde_json::from_value(
        channel.diff_probe(json!({"step":"editPrepare","form":form,"stage":shape.stage}))?,
    )
    .map_err(|_| FAILED)?;
    let plan = match prepared.plan(form, &shape) {
        Ok(plan) => plan,
        Err(error) => return reject(channel, error),
    };
    let patch_effect = form == "patch"
        || (form == "stage" && shape.stage.as_deref() == Some("commit") && prepared.payload_patch == Some(true));
    if prepared.patch_format.is_some() != patch_effect || (direct && patch_effect) {
        return Err(FAILED);
    }
    if prepared.patch_format == Some(PatchFormat::Unified) {
        verify()?;
        let admission = channel.diff_probe(json!({"step":"editWorktree"}))?;
        verify()?;
        let meta = std::fs::metadata(root).map_err(|_| FAILED)?;
        if !meta.is_dir() { return Err(FAILED); }
        let receipt = |worktree| json!({
            "coordinator":coordinator,"rootIdentity":[meta.dev().to_string(),meta.ino().to_string()],
            "worktree":worktree
        });
        if admission == receipt("not-inside") { return Err("EDIT_NOT_WORKTREE"); }
        if admission != receipt("inside") { return Err(FAILED); }
    }
    verify()?;
    let reply = channel.diff_probe(json!({"step":"summaries","plan":plan}))?;
    verify()?;
    let outcome: Outcome = serde_json::from_value(reply).map_err(|_| FAILED)?;
    let mutation = match outcome.mutation_effect.as_deref() {
        Some(effect @ ("applied" | "none" | "unknown")) => effect,
        None if !shape.dry_run && outcome.changed => "applied",
        None => "none",
        _ => return Err(FAILED),
    };
    let post = shape.stage.is_none() || shape.stage.as_deref() == Some("commit");
    Ok(
        json!({"ok":true,"edit":{"form":form,"ok":outcome.ok,"mutationEffect":mutation,"post":post,
        "runChecks":post && shape.run_checks&&!shape.dry_run,
        "returnDiff":post && shape.return_diff&&!shape.dry_run&&form!="environment"}}),
    )
}

impl LiveReadProfile {
    pub fn prepare_installed_edit(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        // Only the outer WRITE gate can construct this request. Use precisely
        // its normalized alias or direct root, never a path from a file operand.
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "workspace" | "root" | "work_id"))
            || args.contains_key("workspace") == args.contains_key("root")
        {
            return Err(INVALID);
        }
        let effect = self.prepare_effect(
            &args,
            principal,
            &aliases,
            connector,
            Some(PreparePolicy {
                configured: |_, _, _| Ok(()),
                direct: Some(|_, _, _| Ok(())),
            }),
        )?;
        if effect.is_terminal_reference() {
            return Err("TASK_NOT_ACTIVE");
        }
        let scope = InstalledPreparedScope {
            workspace_alias: effect.workspace().to_owned(),
            work_id: effect.work_id().map(str::to_owned),
            work_phase: if effect.work_id().is_some() {
                WorkPhase::Active
            } else {
                WorkPhase::Independent
            },
            clear_revision: effect.clear_revision(),
        };
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope,
            execute: Box::new(move |request_id, channel| {
                self.with_actor(
                    effect.work_id().is_some(),
                    &effect.fingerprint,
                    &aliases,
                    effect.connector,
                    |actor, config| {
                        let profile = actor.profile;
                        let direct = matches!(&effect.target, ReadTarget::Direct(_));
                        let root = match &effect.target {
                            ReadTarget::Configured { workspace, .. } => {
                                workspace.root.to_str().ok_or(FAILED)?.to_owned()
                            }
                            ReadTarget::Direct(scope) => scope
                                .with_search_source(profile, |root, _, _| {
                                    Ok(Value::String(root.to_str().ok_or(FAILED)?.to_owned()))
                                })?
                                .as_str()
                                .ok_or(FAILED)?
                                .to_owned(),
                        };
                        let before = leased_work_stamp(actor, &effect, request_id)?;
                        let mut verify = || {
                            self.with_verified_state(|_, _, _| {
                                effect.verify(actor, config, false)?;
                                if !profile_is_exclusive_to_service(config, profile)
                                    || leased_work_stamp(actor, &effect, request_id)? != before
                                {
                                    return Err(FAILED);
                                }
                                Ok(())
                            })
                        };
                        verify()?;
                        channel.started()?;
                        run(
                            channel,
                            effect.workspace(),
                            &root,
                            effect.work_id(),
                            direct,
                            request_id,
                            effect.clear_revision(),
                            &mut verify,
                        )
                    },
                )
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(keys: &[&str]) -> Value {
        json!({"fields": keys, "stage": null, "env": keys.contains(&"envAction"),
          "rename": keys.contains(&"semantic"), "symbol": keys.contains(&"symbolEdit"),
          "path": true, "old": true, "dryRun": false, "runChecks": false, "returnDiff": false})
    }
    fn shape(value: Value) -> Shape {
        serde_json::from_value(value).unwrap()
    }
    fn prepared(value: Value) -> Prepared {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn one_form_only_and_direct_policy() {
        let cases: &[(&[&str], &str, bool)] = &[
            (&["content"], "content", true),
            (&["oldText", "newText", "occurrence"], "exact", true),
            (&["replacements"], "exact", true),
            (&["edits"], "batch", true),
            (&["file"], "artifact", true),
            (&["envAction"], "environment", true),
            (&["updateText"], "patch", false),
            (&["semantic"], "semantic", false),
            (&["symbolEdit"], "symbol", false),
        ];
        for (keys, form, direct) in cases {
            let selected = shape(fields(keys));
            assert_eq!(selected.select(false).unwrap(), *form);
            assert_eq!(selected.select(true).is_ok(), *direct);
            for (other, _, _) in cases {
                if keys != other {
                    let both = [*keys, *other].concat();
                    assert!(shape(fields(&both)).select(false).is_err());
                }
            }
        }
        for keys in [
            &[][..],
            &["writeId"],
            &["newText"],
            &["oldText"],
            &["occurrence"],
        ] {
            assert!(shape(fields(keys)).select(false).is_err());
        }
        let mut unsafe_direct = fields(&["content"]);
        unsafe_direct["runChecks"] = json!(true);
        assert!(shape(unsafe_direct).select(true).is_err());
        let mut extra = fields(&["content"]);
        extra["content"] = json!("not a fact");
        assert!(serde_json::from_value::<Shape>(extra).is_err());
    }

    #[test]
    fn batch_cap_and_staging_are_canonical() {
        let request = shape(fields(&["edits"]));
        let write =
            json!({"lines":180,"bytes":8000,"old":false,"scalar":false,"replacements":null});
        let mut lines = write.clone();
        lines["lines"] = json!(181);
        let mut bytes = write.clone();
        bytes["bytes"] = json!(8001);
        let mut exact =
            json!({"lines":0,"bytes":null,"old":false,"scalar":false,"replacements":500});
        let mut body =
            json!({"rows":[write,lines,bytes,exact], "inputBytes":8388608, "payloadPatch":null});
        assert_eq!(
            prepared(body.clone()).plan("batch", &request).unwrap()["recipes"],
            json!(["write", "write:staged", "write:staged", "replace"])
        );
        body["inputBytes"] = json!(8388609);
        assert!(prepared(body.clone()).plan("batch", &request).is_err());
        body["inputBytes"] = json!(1);
        exact["replacements"] = json!(501);
        body["rows"] = json!([exact]);
        assert!(prepared(body.clone()).plan("batch", &request).is_err());
        for n in [0, 100, 101] {
            body["rows"] = json!(vec![write.clone(); n]);
            assert_eq!(
                prepared(body.clone()).plan("batch", &request).is_ok(),
                n == 100
            );
        }
    }

    #[test]
    fn stage_transition_is_bound_to_payload_kind() {
        for phase in ["start", "append", "commit", "abort"] {
            let chunk = matches!(phase, "start" | "append");
            let mut input = fields(if chunk {
                &["stage", "updateText"]
            } else {
                &["stage", "writeId"]
            });
            input["stage"] = json!(phase);
            let request = shape(input.clone());
            assert_eq!(request.select(false).unwrap(), "stage");
            assert!(request.select(true).is_err());
            let mut facts =
                json!({"rows":[],"inputBytes":0,"payloadPatch":(phase!="start").then_some(true)});
            assert_eq!(
                prepared(facts.clone()).plan("stage", &request).unwrap()["patch"],
                true
            );
            facts["payloadPatch"] = json!(false);
            assert_eq!(prepared(facts).plan("stage", &request).is_err(), chunk);
            input["dryRun"] = json!(true);
            assert_eq!(shape(input).select(false).is_ok(), phase == "commit");
        }
    }

    struct Host {
        input: Value,
        steps: Vec<Value>,
        drop_ack: bool,
    }
    impl EffectChannel for Host {
        fn started(&mut self) -> Result<(), &'static str> {
            panic!("already admitted")
        }
        fn diff_probe(&mut self, probe: Value) -> ActionResult {
            self.steps.push(probe.clone());
            match probe["step"].as_str() {
                Some("editOpen") => Ok(self.input.clone()),
                Some("editPrepare") => Ok(
                    json!({"rows":[{"lines":2,"bytes":5,"old":false,"scalar":false,"replacements":null}],
                    "inputBytes":0,"payloadPatch":null}),
                ),
                Some("summaries") if probe.get("reject").is_some() => Ok(Value::Null),
                Some("summaries") if self.drop_ack => Err("ACK_LOST"),
                Some("summaries") => Ok(json!({"ok":true,"mutationEffect":null,"changed":true})),
                _ => panic!("unexpected private turn"),
            }
        }
    }

    #[test]
    fn only_a_matching_unified_worktree_receipt_can_issue_the_patch_recipe() {
        use std::collections::VecDeque;

        struct PatchHost {
            input: Value,
            facts: Value,
            receipt: Value,
            stages: Vec<String>,
        }
        impl EffectChannel for PatchHost {
            fn started(&mut self) -> Result<(), &'static str> {
                panic!("already admitted")
            }
            fn diff_probe(&mut self, probe: Value) -> ActionResult {
                let step = probe["step"].as_str().unwrap();
                self.stages.push(step.to_owned());
                match step {
                    "editOpen" => Ok(self.input.clone()),
                    "editPrepare" => Ok(self.facts.clone()),
                    "editWorktree" => {
                        assert_eq!(probe, json!({"step":"editWorktree"}));
                        Ok(self.receipt.clone())
                    }
                    "summaries" => Ok(json!({"ok":true,"mutationEffect":null,"changed":true})),
                    _ => panic!("unexpected Edit turn"),
                }
            }
        }
        let request = "01234567-89ab-cdef-0123-456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let meta = std::fs::metadata(root).unwrap();
        let receipt = json!({"coordinator":request,"rootIdentity":[meta.dev().to_string(),meta.ino().to_string()],
            "worktree":"inside"});
        for staged in [false, true] {
            for scenario in ["inside","foreign","outside","stale","structured","missing-format"] {
                let mut input = if staged { fields(&["stage","writeId"]) } else { fields(&["updateText"]) };
                if staged { input["stage"] = json!("commit"); }
                let mut host = PatchHost {
                    input, facts: json!({"rows":[],"inputBytes":0,"payloadPatch":staged.then_some(true),
                        "patchFormat":match scenario {
                            "structured" => Some("openai-patch"), "missing-format" => None, _ => Some("unified-diff")
                        }}),
                    receipt: receipt.clone(), stages: Vec::new(),
                };
                if scenario == "foreign" { host.receipt["coordinator"] = json!("different"); }
                if scenario == "outside" { host.receipt["worktree"] = json!("not-inside"); }
                let mut verify = if scenario == "stale" {
                    VecDeque::from([Ok(()), Err("TASK_HISTORY_UNAVAILABLE")])
                } else { VecDeque::new() };
                let result = run(&mut host,"project",root,Some("work"),false,request,Some(4),
                    &mut ||verify.pop_front().unwrap_or(Ok(())));
                let needs_guest = !matches!(scenario,"structured" | "missing-format");
                let succeeds = matches!(scenario,"inside" | "structured");
                assert_eq!(host.stages.iter().any(|v| v=="editWorktree"), needs_guest);
                assert_eq!(host.stages.iter().any(|v| v=="summaries"), succeeds);
                match scenario {
                    "outside" => assert_eq!(result,Err("EDIT_NOT_WORKTREE")),
                    "foreign" | "missing-format" => assert_eq!(result,Err(FAILED)),
                    "stale" => assert_eq!(result,Err("TASK_HISTORY_UNAVAILABLE")),
                    _ => assert_eq!(result.unwrap()["edit"]["form"],if staged { "stage" } else { "patch" }),
                }
            }
        }
    }

    #[test]
    fn stale_work_and_lost_ack_never_retry_or_disclose() {
        for fail in 0..4 {
            let mut host = Host {
                input: fields(&["content"]),
                steps: vec![],
                drop_ack: fail == 3,
            };
            host.input["runChecks"] = json!(true);
            let mut current = 0;
            let result = run(
                &mut host,
                "project",
                "/inert",
                Some("work"),
                false,
                "01234567-89ab-cdef-0123-456789abcdef",
                Some(4),
                &mut || {
                    current += 1;
                    if current == fail {
                        Err("STALE")
                    } else {
                        Ok(())
                    }
                },
            );
            assert_eq!(
                host.steps
                    .iter()
                    .filter(|v| v.get("plan").is_some())
                    .count(),
                usize::from(fail != 1)
            );
            match fail {
                0 => assert_eq!(
                    result.unwrap()["edit"],
                    json!({"form":"content","ok":true,"mutationEffect":"applied","post":true,"runChecks":true,"returnDiff":false})
                ),
                1 | 2 => assert_eq!(result.unwrap_err(), "STALE"),
                _ => assert_eq!(result.unwrap_err(), "ACK_LOST"),
            }
        }
        let mut host = Host {
            input: fields(&["content", "edits"]),
            steps: vec![],
            drop_ack: false,
        };
        assert_eq!(
            run(&mut host, "project", "/inert", None, false,
                "01234567-89ab-cdef-0123-456789abcdef", None,
                &mut || panic!("no effect"))
            .unwrap_err(),
            INVALID
        );
        assert_eq!(host.steps.len(), 2);
        assert!(host.steps[1].get("reject").is_some() && host.steps[1].get("plan").is_none());
    }
}
