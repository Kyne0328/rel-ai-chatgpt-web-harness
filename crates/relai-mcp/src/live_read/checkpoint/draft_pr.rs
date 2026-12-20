//! Ordinary local PR draft. The existing review channel supplies fixed,
//! read-only Git observations; no remote operation is available.
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashSet, os::unix::fs::MetadataExt};

const FAIL: &str = "DRAFT_PR_UNAVAILABLE";
const LOCAL_ONLY: &str = "No cached remote default branch was identified; using the local base only. No remote was contacted.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Open {
    admission: Value,
    base: Option<String>,
    head: Option<String>,
    title_supplied: bool,
    body_supplied: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Symbolic {
    complete: bool,
    value: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revisions {
    complete: bool,
    commits: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    complete: bool,
    blank: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Files {
    complete: bool,
    truncated: bool,
    stdout: String,
}

fn probe<T: DeserializeOwned>(
    channel: &mut dyn EffectChannel,
    query: Value,
) -> Result<T, &'static str> {
    serde_json::from_value(channel.diff_probe(query)?).map_err(|_| FAIL)
}

struct Base {
    kind: &'static str,
    label: String,
    tracking: Option<String>,
}

fn allowed_remote(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}

// The host supplies locale-collated names; origin always takes precedence.
// Hold the *full* cached ref for resolution, never a same-spelled local head.
fn choose_base(
    channel: &mut dyn EffectChannel,
    supplied: Option<String>,
) -> Result<Base, &'static str> {
    if let Some(label) = supplied {
        return Ok(Base {
            kind: "supplied",
            label,
            tracking: None,
        });
    }
    let names: Vec<String> = probe(channel, json!({"step":"draftRemotes"}))?;
    let mut ordered: Vec<_> = names
        .iter()
        .enumerate()
        .filter(|(_, name)| allowed_remote(name))
        .collect();
    ordered.sort_by_key(|(_, name)| name.as_str() != "origin");
    for (ordinal, name) in ordered {
        let observation: Symbolic =
            probe(channel, json!({"step":"draftSymbolic","ordinal":ordinal}))?;
        if observation.complete
            && let Some(label) = observation
                .value
                .strip_prefix(&format!("refs/remotes/{name}/"))
            && !label.is_empty()
        {
            let quoted = serde_json::to_string(label).map_err(|_| FAIL)?;
            return Ok(Base {
                kind: "tracking",
                label: quoted[1..quoted.len() - 1].to_owned(),
                tracking: Some(observation.value),
            });
        }
    }
    for branch in ["main", "master"] {
        if probe::<bool>(channel, json!({"step":"draftLocal","branch":branch}))? {
            return Ok(Base {
                kind: branch,
                label: branch.to_owned(),
                tracking: None,
            });
        }
    }
    Ok(Base {
        kind: "current",
        label: probe(channel, json!({"step":"draftBase"}))?,
        tracking: None,
    })
}

fn paths(list: &str) -> Vec<&str> {
    let mut seen = HashSet::new();
    list.split('\0')
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect()
}

fn generated_body(files: &[&str]) -> String {
    let mut lines = vec![
        "## Summary".into(),
        "".into(),
        format!("- Changes prepared from `{}` file(s)", files.len()),
        "".into(),
        "## Files".into(),
        "".into(),
    ];
    lines.extend(files.iter().take(50).map(|s| format!("- `{s}`")));
    lines.join("\n")
}

fn pinned(commits: &[String]) -> bool {
    commits.len() == 2
        && commits
            .iter()
            .all(|s| (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn run(
    channel: &mut dyn EffectChannel,
    alias: &str,
    root: &str,
    work: Option<&str>,
    coordinator: &str,
    clear_revision: Option<u64>,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
) -> ActionResult {
    verify()?;
    let open: Open = probe(
        channel,
        json!({"step":"draftOpen","alias":alias,"root":root,"workId":work,
            "coordinator":coordinator,"clearRevision":clear_revision}),
    )?;
    verify()?;
    let meta = std::fs::metadata(root).map_err(|_| FAIL)?;
    if !meta.is_dir() {
        return Err(FAIL);
    }
    let receipt = |worktree| {
        json!({"coordinator":coordinator,
        "rootIdentity":[meta.dev().to_string(),meta.ino().to_string()],"worktree":worktree})
    };
    if open.admission == receipt("not-inside") {
        return Err("DRAFT_PR_NOT_WORKTREE");
    }
    if open.admission != receipt("inside") {
        return Err(FAIL);
    }
    let head: String = match open.head {
        Some(label) => label,
        None => probe(channel, json!({"step":"draftHead"}))?,
    };
    let base = choose_base(channel, open.base)?;
    let label = &base.label;
    let mut warnings = Vec::new();
    if !matches!(base.kind, "tracking" | "supplied") {
        warnings.push(LOCAL_ONLY.to_owned());
    }
    // A null slot means "reattach the original opaque trimmed text". Never
    // round-trip arbitrary user strings through serde's Unicode scalar model.
    let mut draft = json!({"ok":false,"workspace":alias,"base":label,"head":head,
        "title":(!open.title_supplied).then(||format!("Merge {head} into {label}")),
        "body":(!open.body_supplied).then_some(""),
        "changedFiles":[],"changedFileCount":0,"emptyDiff":false,"draftOnly":true,"remoteChanged":false});
    let refs: Revisions = probe(channel, json!({"step":"draftResolve","base":base.kind}))?;
    if !refs.complete || !pinned(&refs.commits) {
        draft["error"] = if let Some(full) = base.tracking
            && !probe::<bool>(channel, json!({"step":"draftCached"}))?
        {
            json!(format!(
                "No cached commit for the remote default branch {full}. No remote was contacted; refresh tracking refs or specify a base."
            ))
        } else {
            json!("Could not resolve both pull request references to commits.")
        };
        draft["revisions"] = json!(true);
    } else {
        // Both observations use this exact commit pair, even if a ref moves.
        let patch: Patch = probe(
            channel,
            json!({"step":"draftPatch","base":refs.commits[0],"head":refs.commits[1]}),
        )?;
        let files: Files = probe(channel, json!({"step":"draftFiles"}))?;
        let complete = files.complete && !files.truncated;
        let changed = if complete {
            paths(&files.stdout)
        } else {
            Vec::new()
        };
        let empty = patch.complete && complete && changed.is_empty() && patch.blank;
        draft["ok"] = json!(patch.complete && complete && !empty);
        draft["emptyDiff"] = json!(empty);
        draft["changedFileCount"] = json!(changed.len());
        draft["changedFiles"] = json!(changed);
        if !open.body_supplied {
            draft["body"] = json!(generated_body(&changed));
        }
        if empty {
            warnings.push(format!(
                "No diff between {label} and {head}; refusing to draft an empty pull request."
            ));
        }
        draft["diff"] = json!(true);
        if !complete {
            draft["error"] = json!("Could not read the complete changed-file list.");
            draft["fileList"] = json!(true);
        }
    }
    if !warnings.is_empty() {
        draft["warning"] = json!(warnings.join(" "));
    }
    if !probe::<bool>(channel, json!({"step":"summaries"}))? {
        return Err(FAIL);
    }
    verify()?;
    Ok(json!({"ok":true,"draft":draft}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Mock(VecDeque<(&'static str, Value)>, Vec<Value>);
    impl EffectChannel for Mock {
        fn started(&mut self) -> Result<(), &'static str> {
            panic!("outer owner admitted first")
        }
        fn diff_probe(&mut self, probe: Value) -> ActionResult {
            let (step, value) = self.0.pop_front().expect("unexpected Git request");
            assert_eq!(probe["step"], step);
            self.1.push(probe);
            Ok(value)
        }
    }
    const REQUEST: &str = "01234567-89ab-cdef-0123-456789abcdef";
    fn open(base: Value, head: Value) -> Value {
        json!({"base":base,"head":head,"titleSupplied":false,"bodySupplied":false})
    }
    fn admission(root: &str, worktree: &str) -> Value {
        let meta = std::fs::metadata(root).unwrap();
        json!({"coordinator":REQUEST,"rootIdentity":[meta.dev().to_string(),meta.ino().to_string()],
            "worktree":worktree})
    }
    fn pair() -> Value {
        json!({"complete":true,"commits":["1".repeat(40),"e".repeat(64)]})
    }
    fn finish(mock: &mut Mock) -> Value {
        mock.0.push_back(("summaries", json!(true)));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        mock.0[0].1["admission"] = admission(root, "inside");
        let outcome = run(
            mock,
            "fixture",
            root,
            Some("work"),
            REQUEST,
            Some(4),
            &mut || Ok(()),
        )
        .unwrap();
        assert!(mock.0.is_empty());
        assert_eq!(
            mock.1[0],
            json!({"step":"draftOpen","alias":"fixture","root":root,"workId":"work",
                "coordinator":REQUEST,"clearRevision":4})
        );
        assert_eq!(outcome["draft"]["draftOnly"], true);
        assert_eq!(outcome["draft"]["remoteChanged"], false);
        outcome["draft"].clone()
    }
    #[test]
    fn independent_draft_requires_exact_worktree_receipt_before_any_ref_probe() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        for (key, value, expected) in [
            ("worktree", json!("not-inside"), "DRAFT_PR_NOT_WORKTREE"),
            ("worktree", json!(true), FAIL),
            ("coordinator", json!("another-request"), FAIL),
            ("rootIdentity", json!(["0", "0"]), FAIL),
        ] {
            let mut options = open(Value::Null, Value::Null);
            options["admission"] = admission(root, "inside");
            options["admission"][key] = value;
            let mut mock = Mock(VecDeque::from([("draftOpen", options)]), Vec::new());
            assert_eq!(
                run(&mut mock, "fixture", root, None, REQUEST, None, &mut || Ok(
                    ()
                )),
                Err(expected)
            );
            assert_eq!(
                mock.1,
                [json!({"step":"draftOpen","alias":"fixture","root":root,
                "workId":null,"coordinator":REQUEST,"clearRevision":null})]
            );
        }
    }

    #[test]
    fn a_bound_draft_rechecks_the_work_fence_after_the_guest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let mut options = open(Value::Null, Value::Null);
        options["admission"] = admission(root, "inside");
        let mut mock = Mock(VecDeque::from([("draftOpen", options)]), Vec::new());
        let mut rechecks = [Ok(()), Err("TASK_HISTORY_UNAVAILABLE")].into_iter();
        let effect = run(
            &mut mock,
            "fixture",
            root,
            Some("work"),
            REQUEST,
            Some(4),
            &mut || rechecks.next().expect("unexpected Work fence check"),
        );
        assert_eq!(effect, Err("TASK_HISTORY_UNAVAILABLE"));
        assert_eq!(mock.1.len(), 1);
        assert_eq!(mock.1[0]["coordinator"], REQUEST);
        assert_eq!(mock.1[0]["workId"], "work");
        assert_eq!(mock.1[0]["clearRevision"], 4);
    }

    #[test]
    fn cached_origin_wins_and_preserves_snapshot_and_path_bytes() {
        let mut mock = Mock(
            VecDeque::from([
                ("draftOpen", open(Value::Null, Value::Null)),
                ("draftHead", json!("HEAD")),
                ("draftRemotes", json!(["-bad", "a", "bad..name", "origin"])),
                (
                    "draftSymbolic",
                    json!({"complete":true,"value":"refs/remotes/origin/trunk"}),
                ),
                ("draftResolve", pair()),
                ("draftPatch", json!({"complete":true,"blank":false})),
                (
                    "draftFiles",
                    json!({"complete":true,"truncated":false,"stdout":" a \0b\nc\0 a \0"}),
                ),
            ]),
            Vec::new(),
        );
        let draft = finish(&mut mock);
        assert_eq!(mock.1[3]["ordinal"], 3);
        assert_eq!(mock.1[4]["base"], "tracking");
        assert_eq!(mock.1[5]["base"], "1".repeat(40));
        assert_eq!(mock.1[5]["head"], "e".repeat(64));
        assert_eq!(draft["title"], "Merge HEAD into trunk");
        assert_eq!(draft["changedFiles"], json!([" a ", "b\nc"]));
        assert_eq!(
            draft["body"],
            "## Summary\n\n- Changes prepared from `2` file(s)\n\n## Files\n\n- ` a `\n- `b\nc`"
        );
        assert_eq!(draft["ok"], true);
        assert!(draft.get("warning").is_none());
    }
    #[test]
    fn dangling_or_unresolved_cached_refs_never_start_a_patch() {
        for cached in [true, false] {
            let mut mock = Mock(
                VecDeque::from([
                    ("draftOpen", open(Value::Null, json!("topic"))),
                    ("draftRemotes", json!(["a", "b"])),
                    (
                        "draftSymbolic",
                        json!({"complete":true,"value":"refs/remotes/other/base"}),
                    ),
                    (
                        "draftSymbolic",
                        json!({"complete":true,"value":"refs/remotes/b/base"}),
                    ),
                    (
                        "draftResolve",
                        json!({"complete":true,"commits":["not-a-commit","e".repeat(40)]}),
                    ),
                    ("draftCached", json!(cached)),
                ]),
                Vec::new(),
            );
            let draft = finish(&mut mock);
            assert_eq!(draft["ok"], false);
            assert_eq!(draft["revisions"], true);
            assert_eq!(draft["body"], "");
            assert_eq!(
                draft["error"]
                    .as_str()
                    .unwrap()
                    .contains("refs/remotes/b/base"),
                !cached
            );
            assert!(draft.get("diff").is_none());
        }
    }
    #[test]
    fn local_fallback_empty_and_incomplete_lists_are_not_successes() {
        for partial in [true, false] {
            let mut mock = Mock(
                VecDeque::from([
                    ("draftOpen", open(Value::Null, json!("topic"))),
                    ("draftRemotes", json!([])),
                    ("draftLocal", json!(false)),
                    ("draftLocal", json!(true)),
                    ("draftResolve", pair()),
                    ("draftPatch", json!({"complete":true,"blank":true})),
                    (
                        "draftFiles",
                        json!({"complete":true,"truncated":partial,"stdout":if partial {"fragment"} else {""}}),
                    ),
                ]),
                Vec::new(),
            );
            let draft = finish(&mut mock);
            assert_eq!(mock.1[2]["branch"], "main");
            assert_eq!(mock.1[3]["branch"], "master");
            assert_eq!(draft["ok"], false);
            assert_eq!(draft["emptyDiff"], !partial);
            assert_eq!(draft["changedFiles"], json!([]));
            assert_eq!(draft.get("fileList").is_some(), partial);
            assert!(draft["warning"].as_str().unwrap().starts_with(LOCAL_ONLY));
        }
    }
    #[test]
    fn explicit_refs_and_text_avoid_discovery_and_limit_only_body_preview() {
        let mut options = open(json!("release"), json!("feature"));
        options["titleSupplied"] = json!(true);
        options["bodySupplied"] = json!(true);
        let mut mock = Mock(
            VecDeque::from([
                ("draftOpen", options),
                ("draftResolve", pair()),
                ("draftPatch", json!({"complete":true,"blank":false})),
                (
                    "draftFiles",
                    json!({"complete":true,"truncated":false,"stdout":"one\0"}),
                ),
            ]),
            Vec::new(),
        );
        let draft = finish(&mut mock);
        assert_eq!(mock.1[1]["base"], "supplied");
        assert!(draft["title"].is_null() && draft["body"].is_null());
        let body = generated_body(&["file"; 51]);
        assert!(body.contains("`51`") && body.matches("- `file`").count() == 50);
        let args = json!({"action":"draft_pr","workspace":"fixture","path":"escaped"});
        assert!(super::super::select(args.as_object().unwrap()).is_err());
    }
}
