//! Selected Git Restore. The authenticated host retains its safety policy,
//! process scheduler, and the opaque summary of the one actual write. Only
//! this owner constructs the literal Git selection, admits the complete index
//! snapshot, and authorizes the single terminal mutation.
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;

const FAIL: &str = "RESTORE_UNAVAILABLE";
const NOT_TRACKED: &str =
    "Restore requires exact tracked file paths in the index. No files were restored.";
const UNVERIFIED: &str = "Could not verify the Git index. No files were restored. Check repository status before retrying.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Outcome {
    executed: Option<bool>,
    exit_code: Option<i64>,
    cancelled: bool,
    timed_out: bool,
    termination_confirmed: Option<bool>,
    output_finalization_timed_out: bool,
}
impl Outcome {
    fn complete(&self) -> bool {
        self.executed == Some(true)
            && self.exit_code == Some(0)
            && !self.cancelled
            && !self.timed_out
            && self.termination_confirmed != Some(false)
            && !self.output_finalization_timed_out
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Index {
    outcome: Outcome,
    stdout: String,
    truncated: bool,
}

fn selection(paths: &[String]) -> Result<Vec<String>, &'static str> {
    if !(1..=100).contains(&paths.len()) {
        return Err(FAIL);
    }
    let mut unique = HashSet::new();
    let mut specs = Vec::with_capacity(2 * paths.len());
    for file in paths {
        if file.encode_utf16().count() > 512
            || file.contains(['\0', '\\', ':', '*', '?', '[', ']'])
            || file
                .split('/')
                .any(|part| matches!(part, "" | "." | ".." | ".git"))
            || !unique.insert(file)
        {
            return Err(FAIL);
        }
        // Even a literal pathspec alone can match descendants if the index
        // changes before restore. The identical exclusion travels both times.
        specs.push(format!(":(literal){file}"));
        specs.push(format!(":(exclude,literal){file}/"));
    }
    Ok(specs)
}

fn tracked(row: &str) -> Option<&str> {
    let (header, file) = row.split_once('\t')?;
    let (mode, rest) = header.split_once(' ')?;
    let oid = rest.strip_suffix(" 0")?;
    (matches!(mode, "100644" | "100755" | "120000")
        && !file.is_empty()
        && !oid.is_empty()
        && oid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then_some(file)
}

impl Index {
    fn refusal(&self, paths: &[String]) -> Option<&'static str> {
        if self.truncated
            || !self.outcome.complete()
            || (!self.stdout.is_empty() && !self.stdout.ends_with('\0'))
        {
            return Some(UNVERIFIED);
        }
        let files: HashSet<_> = self
            .stdout
            .split_terminator('\0')
            .filter_map(tracked)
            .collect();
        (!paths.iter().all(|path| files.contains(path.as_str()))).then_some(NOT_TRACKED)
    }
}

pub(super) fn run(
    channel: &mut dyn EffectChannel,
    alias: &str,
    root: &str,
    work_id: Option<&str>,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
) -> ActionResult {
    let paths: Vec<String> = serde_json::from_value(channel.diff_probe(json!({
        "step":"restoreOpen","alias":alias,"root":root,"workId":work_id
    }))?)
    .map_err(|_| FAIL)?;
    let specs = selection(&paths)?;
    let index: Index = serde_json::from_value(channel.diff_probe(json!({
        "step":"restoreIndex","specs":specs
    }))?)
    .map_err(|_| FAIL)?;
    let denial = index.refusal(&paths);
    // Re-admit the same Work and root after all preflight I/O, before
    // issuing a one-shot permit. No SQLite transaction spans a Git call.
    verify()?;
    let ack = channel.diff_probe(json!({"step":"summaries","apply":denial.is_none()}))?;
    verify()?;
    if let Some(error) = denial {
        if !ack.is_null() {
            return Err(FAIL);
        }
        return Ok(json!({"ok":true,"restore":{
            "ok":false,"executed":false,"workspace":alias,"mode":"paths","paths":paths,
            "mutationEffect":"none","changedFiles":[],"error":error
        }}));
    }
    let outcome: Outcome = serde_json::from_value(ack).map_err(|_| FAIL)?;
    let mut body = json!({"workspace":alias,"mode":"paths","paths":paths,
        "ok":outcome.complete(),"mutationEffect":"none"});
    if outcome.executed != Some(false) {
        body["mutationEffect"] = json!("unknown");
        body["possibleChangedFiles"] = json!(paths);
    }
    Ok(json!({"ok":true,"restore":body}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::Cell;

    fn outcome() -> Value {
        json!({"executed":true,"exitCode":0,"timedOut":false,"cancelled":false,
            "terminationConfirmed":true,"outputFinalizationTimedOut":false})
    }

    #[test]
    fn literal_scope_and_stage_zero() {
        for bad in [
            "",
            ".",
            "..",
            ".git/index",
            "a//b",
            "/x",
            "*",
            "x?",
            "[a]",
            ":(glob)x",
            "a\\b",
        ] {
            assert!(selection(&[bad.into()]).is_err());
        }
        assert!(selection(&["x".into(), "x".into()]).is_err());
        assert!(selection(&[]).is_err());
        for mode in ["100644", "100755", "120000"] {
            assert_eq!(
                tracked(&format!("{mode} 0123abc 0\ta\nb\tc")),
                Some("a\nb\tc")
            );
        }
        for row in [
            "160000 1 0\ta",
            "040000 1 0\ta",
            "100644 foo 0\ta",
            "100644 aa 3\ta",
        ] {
            assert!(tracked(row).is_none());
        }
    }

    struct Host {
        index: Value,
        apply: Option<bool>,
        phase: usize,
    }
    impl EffectChannel for Host {
        fn started(&mut self) -> Result<(), &'static str> {
            unreachable!()
        }
        fn diff_probe(&mut self, query: Value) -> ActionResult {
            self.phase += 1;
            match self.phase {
                1 => {
                    assert_eq!(query["step"], "restoreOpen");
                    Ok(json!(["a", "two"]))
                }
                2 => {
                    assert_eq!(
                        query,
                        json!({"step":"restoreIndex","specs":[
                        ":(literal)a",":(exclude,literal)a/",":(literal)two",":(exclude,literal)two/"]})
                    );
                    Ok(self.index.clone())
                }
                3 => {
                    assert_eq!(query["step"], "summaries");
                    self.apply = query["apply"].as_bool();
                    Ok(if self.apply == Some(true) {
                        outcome()
                    } else {
                        Value::Null
                    })
                }
                _ => panic!("second terminal permit"),
            }
        }
    }

    #[test]
    fn exact_all_or_none_and_work_fences() {
        let good = json!({"outcome":outcome(),"truncated":false,"stdout":"100644 a 0\ta\x00100755 b 0\ttwo\0"});
        let host = || Host {
            index: good.clone(),
            apply: None,
            phase: 0,
        };
        for (field, value) in [
            ("/stdout", json!("100644 a 0\ta\0")),
            ("/stdout", json!("100644 a 0\ta\x00100755 b 0\ttwo")),
            ("/truncated", json!(true)),
            ("/outcome/exitCode", json!(1)),
            ("/outcome/executed", json!(false)),
            ("/outcome/timedOut", json!(true)),
            ("/outcome/cancelled", json!(true)),
            ("/outcome/terminationConfirmed", json!(false)),
            ("/outcome/outputFinalizationTimedOut", json!(true)),
        ] {
            let mut h = host();
            *h.index.pointer_mut(field).unwrap() = value;
            let reply = run(&mut h, "app", "/fixture", None, &mut || Ok(())).unwrap();
            assert_eq!(h.apply, Some(false));
            assert_eq!(reply["restore"]["mutationEffect"], "none");
        }
        for stale in [0, 1, 2] {
            let mut h = host();
            let stamp = Cell::new(0);
            let result = run(&mut h, "app", "/fixture", Some("work"), &mut || {
                stamp.set(stamp.get() + 1);
                if stamp.get() == stale {
                    Err("STALE")
                } else {
                    Ok(())
                }
            });
            assert_eq!(h.apply, if stale == 1 { None } else { Some(true) });
            if stale > 0 {
                assert_eq!(result, Err("STALE"));
            } else {
                let body = &result.unwrap()["restore"];
                assert_eq!(body["ok"], true);
                assert_eq!(body["mutationEffect"], "unknown");
                assert_eq!(body["possibleChangedFiles"], json!(["a", "two"]));
            }
        }
    }
}
