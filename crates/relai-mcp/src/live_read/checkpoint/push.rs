//! Installed Publish Push owns selection and result classification. The
//! process host supplies fixed Git observations and executes one exact
//! selected intent under the ordinary authenticated workspace queue.
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

const UNAVAILABLE: &str = "PUBLISH_PUSH_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    admission: Admission,
    remote: Option<String>,
    branch: Option<String>,
    dry_run: bool,
    set_upstream: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Admission {
    coordinator: String,
    root_identity: [String; 2],
    worktree: Worktree,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Worktree {
    Inside,
    NotInside,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Url {
    starts_with_dash: bool,
    control: bool,
    explicit_helper: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Process {
    executed: bool,
    exit_code: Option<i64>,
    timed_out: bool,
    cancelled: bool,
    spawn_error: bool,
    termination_confirmed: bool,
    output_finalization_timed_out: bool,
}

impl Process {
    fn uncertain_after_start(&self) -> bool {
        self.executed
            && (self.timed_out
                || self.cancelled
                || !self.termination_confirmed
                || self.output_finalization_timed_out)
    }

    fn success(&self) -> bool {
        self.executed
            && self.exit_code == Some(0)
            && !self.timed_out
            && !self.cancelled
            && !self.spawn_error
            && self.termination_confirmed
            && !self.output_finalization_timed_out
    }
}

fn probe<T: DeserializeOwned>(
    channel: &mut dyn EffectChannel,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
    request: Value,
) -> Result<T, &'static str> {
    verify()?;
    let reply = channel.commit_probe(request)?;
    verify()?;
    serde_json::from_value(reply).map_err(|_| UNAVAILABLE)
}

pub(crate) fn safe_remote(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}

pub(crate) fn plain_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('+')
        && !name.starts_with('-')
        && !name.ends_with('/')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.chars().any(|c| {
            matches!(c,
                '\0' | ':' | '~' | '^' | '?' | '*' | '[' | '\\'
                | '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}'
                | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}'
                | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
            )
        })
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
    let input: Input = probe(
        channel,
        verify,
        json!({
            "step":"pushOpen","alias":alias,"root":root,"workId":work,
            "coordinator":coordinator,"clearRevision":clear_revision
        }),
    )?;
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(root).map_err(|_| UNAVAILABLE)?;
    if input.admission.coordinator != coordinator
        || input.admission.root_identity != [meta.dev().to_string(), meta.ino().to_string()]
    {
        return Err(UNAVAILABLE);
    }
    if matches!(input.admission.worktree, Worktree::NotInside) {
        return Err("PUBLISH_PUSH_NOT_WORKTREE");
    }
    let remote = input.remote.as_deref().unwrap_or("origin");
    if !safe_remote(remote) {
        return Err("PUBLISH_PUSH_REMOTE_INVALID");
    }
    if !probe::<bool>(
        channel,
        verify,
        json!({"step":"pushConfigured","remote":remote}),
    )? {
        return Err("PUBLISH_PUSH_REMOTE_NOT_CONFIGURED");
    }
    // URL content, including any embedded credential, stays in the process
    // host. Rust receives the bounded lexical facts needed by this decision.
    let urls: Vec<Url> = probe(channel, verify, json!({"step":"pushUrls","remote":remote}))?;
    if urls.is_empty()
        || urls
            .iter()
            .any(|url| url.starts_with_dash || url.control || url.explicit_helper)
    {
        return Err("PUBLISH_PUSH_REMOTE_UNSAFE");
    }
    let branch = match input.branch {
        Some(branch) => branch,
        None => probe(channel, verify, json!({"step":"pushCurrentBranch"}))?,
    };
    if !plain_branch(&branch) {
        return Err("PUBLISH_PUSH_BRANCH_INVALID");
    }
    let head: String = probe(channel, verify, json!({"step":"pushHead"}))?;
    if !(40..=64).contains(&head.len()) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("PUBLISH_PUSH_HEAD_UNAVAILABLE");
    }
    // This irreversible grant has no retry branch. The host rechecks the
    // original scope and exact observed remote configuration before spawn.
    let result: Process = probe(
        channel,
        verify,
        json!({
            "step":"pushExecute","remote":remote,"branch":branch,
            "dryRun":input.dry_run,"setUpstream":input.set_upstream
        }),
    )
    .map_err(|_| {
        if input.dry_run {
            UNAVAILABLE
        } else {
            "PUBLISH_PUSH_OUTCOME_UNKNOWN"
        }
    })?;
    if !input.dry_run && result.uncertain_after_start() {
        return Err("PUBLISH_PUSH_OUTCOME_UNKNOWN");
    }
    Ok(json!({
        "ok":result.success(),"workspace":alias,"remote":remote,"branch":branch,
        "dryRun":input.dry_run,"setUpstream":input.set_upstream,"push":null
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_is_mandatory_and_bound_to_the_current_push_and_workspace() {
        use std::os::unix::fs::MetadataExt;
        struct Host(Value);
        impl EffectChannel for Host {
            fn started(&mut self) -> Result<(), &'static str> {
                unreachable!()
            }
            fn commit_probe(&mut self, probe: Value) -> ActionResult {
                assert_eq!(probe["step"], "pushOpen");
                assert_eq!(probe["coordinator"], "current");
                assert_eq!(probe["clearRevision"], 7);
                Ok(json!({"admission":self.0,"dryRun":true,"setUpstream":false}))
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_str().unwrap();
        let meta = temp.path().metadata().unwrap();
        let id = [meta.dev().to_string(), meta.ino().to_string()];
        let check = |proof| {
            run(
                &mut Host(proof),
                "p",
                root,
                Some("work"),
                "current",
                Some(7),
                &mut || Ok(()),
            )
            .unwrap_err()
        };
        assert_eq!(
            check(json!({"coordinator":"current","rootIdentity":id,"worktree":"not-inside"})),
            "PUBLISH_PUSH_NOT_WORKTREE"
        );
        for mismatch in [
            Value::Null,
            json!(true),
            json!({"coordinator":"earlier","rootIdentity":id,"worktree":"inside"}),
            json!({"coordinator":"current","rootIdentity":["0","0"],"worktree":"inside"}),
            json!({"coordinator":"current","rootIdentity":id,"worktree":"unknown"}),
        ] {
            assert_eq!(check(mismatch), UNAVAILABLE);
        }
    }

    #[test]
    fn accepts_only_the_stock_scope_and_ref_form() {
        for value in ["origin", "release/mirror", "upstream.prod"] {
            assert!(safe_remote(value), "{value}");
        }
        for value in ["", "-origin", "a..b", "file:///tmp/no", "ext::no", "a b"] {
            assert!(!safe_remote(value), "{value}");
        }
        for value in ["main", "feature/é", "HEAD", "release-1"] {
            assert!(plain_branch(value), "{value}");
        }
        for value in [
            "",
            ":main",
            "+HEAD:main",
            "-main",
            "a:b",
            "a\u{feff}b",
            "a..b",
            "a@{1}",
            "a.lock",
            "a/",
            "a*b",
            "a\0b",
        ] {
            assert!(!plain_branch(value), "{value}");
        }
    }

    #[test]
    fn a_cancelled_process_is_at_risk_only_after_spawn() {
        let mut raw = json!({"executed":false,"exitCode":null,"timedOut":false,"cancelled":true,
            "spawnError":false,"terminationConfirmed":true,"outputFinalizationTimedOut":false});
        assert!(
            !serde_json::from_value::<Process>(raw.clone())
                .unwrap()
                .uncertain_after_start()
        );
        raw["executed"] = json!(true);
        assert!(
            serde_json::from_value::<Process>(raw)
                .unwrap()
                .uncertain_after_start()
        );
    }

    #[test]
    fn every_process_custody_fact_participates_in_success() {
        let base = json!({"executed":true,"exitCode":0,"timedOut":false,"cancelled":false,
            "spawnError":false,"terminationConfirmed":true,"outputFinalizationTimedOut":false});
        assert!(
            serde_json::from_value::<Process>(base.clone())
                .unwrap()
                .success()
        );
        for (key, value) in [
            ("executed", json!(false)),
            ("exitCode", json!(1)),
            ("exitCode", Value::Null),
            ("timedOut", json!(true)),
            ("cancelled", json!(true)),
            ("spawnError", json!(true)),
            ("terminationConfirmed", json!(false)),
            ("outputFinalizationTimedOut", json!(true)),
        ] {
            let mut facts = base.clone();
            facts[key] = value;
            assert!(
                !serde_json::from_value::<Process>(facts).unwrap().success(),
                "{key}"
            );
        }
    }
}
