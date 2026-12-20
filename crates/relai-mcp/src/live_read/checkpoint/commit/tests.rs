use super::*;

const COORDINATOR: &str = "01234567-89ab-cdef-0123-456789abcdef";
const REVISION: u64 = 7;

struct Fake {
    root: tempfile::TempDir,
    calls: Vec<String>,
    info: Value,
    answers: Value,
    mask: String,
    dropped: Option<&'static str>,
}

impl Fake {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let meta = std::fs::metadata(root.path()).unwrap();
        Self {
            root,
            calls: vec![],
            info: json!({"observed":true,"opaque":false,"task":true,"dryRun":false,
                "explicit":true,"addAll":false,"flags":"031","admission":{
                    "coordinator":COORDINATOR,"rootIdentity":[meta.dev().to_string(),meta.ino().to_string()],
                    "worktree":"inside"}}),
            answers: json!({
                "select":true,"add":true,
                "staged":{"complete":true,"unauthorized":false,"unchanged":true},
                "record":{"complete":true,"notExecuted":false},"head":true,
                "reconcile":true,"publish":true,"after":true,"close":null
            }),
            mask: String::new(),
            dropped: None,
        }
    }

    fn execute(&mut self) -> ActionResult {
        self.execute_verified(&mut || Ok(()))
    }

    fn execute_verified(&mut self, verify: &mut dyn FnMut() -> Result<(), &'static str>) -> ActionResult {
        let root = self.root.path().to_str().unwrap().to_owned();
        run(self, "app", &root, Some("work"), COORDINATOR, Some(REVISION), verify)
    }
}

impl EffectChannel for Fake {
    fn started(&mut self) -> Result<(), &'static str> {
        panic!("outer owner already started the action")
    }

    fn commit_probe(&mut self, probe: Value) -> ActionResult {
        let name = probe["step"].as_str().unwrap();
        self.calls.push(name.to_owned());
        if self.dropped == Some(name) {
            return Err("DROPPED");
        }
        match name {
            "open" => {
                assert_eq!(probe, json!({"step":"open","alias":"app","root":self.root.path(),"workId":"work",
                    "coordinator":COORDINATOR,"clearRevision":REVISION}));
                return Ok(self.info.clone());
            }
            "select" => {
                assert_eq!(probe.as_object().unwrap().len(), 3);
                assert_eq!(probe["addAll"], self.info["addAll"]);
                self.mask = probe["mask"].as_str().unwrap().to_owned();
            }
            _ => assert_eq!(probe.as_object().unwrap().len(), 1),
        }
        Ok(self.answers.get(name).unwrap().clone())
    }
}

#[test]
fn admission_is_bound_to_the_current_commit_before_any_index_effect() {
    for (field, value) in [
        ("coordinator", json!("previous")),
        ("rootIdentity", json!(["0", "0"])),
        ("worktree", json!("unexpected")),
        ("argv", json!([])),
    ] {
        let mut host = Fake::new();
        host.info["admission"][field] = value;
        assert_eq!(host.execute(), Err(FAIL));
        assert_eq!(host.calls, ["open"]);
    }
    let mut host = Fake::new();
    host.info["admission"] = Value::Null;
    assert_eq!(host.execute(), Err(FAIL));
    assert_eq!(host.calls, ["open"]);

    let mut host = Fake::new();
    host.info["admission"]["worktree"] = json!("not-inside");
    assert_eq!(host.execute(), Err("PUBLISH_COMMIT_NOT_WORKTREE"));
    assert_eq!(host.calls, ["open"]);
}

#[test]
fn dry_run_selects_only_dirty_paths_without_issuing_git_mutations() {
    let mut host = Fake::new();
    host.info["dryRun"] = json!(true);
    let result = host.execute().unwrap();
    assert_eq!(host.calls, ["open", "select", "close"]);
    assert_eq!(host.mask, "011");
    assert_eq!(result["mutationEffect"], "none");
    assert_eq!(result["dryRun"], true);
}

#[test]
fn refuse_before_index_creation_on_missing_or_ambiguous_ownership() {
    for (field, value) in [
        ("explicit", json!(false)),
        ("flags", json!("000")),
        ("observed", json!(false)),
        ("addAll", json!(true)),
    ] {
        let mut host = Fake::new();
        host.info[field] = value;
        assert_eq!(host.execute().unwrap()["ok"], false);
        assert_eq!(host.calls, ["open", "close"]);
    }
    for (field, value) in [("task",json!(false)),("flags",json!("4")),("argv",json!([]))] {
        let mut host = Fake::new();
        host.info[field] = value;
        assert_eq!(host.execute(), Err(FAIL));
        assert_eq!(host.calls, ["open"]);
    }
}

#[test]
fn reject_incomplete_or_sensitive_staging_and_concurrent_index_changes() {
    for (field, flag) in [("complete",false),("unauthorized",true),("unchanged",false)] {
        let mut host = Fake::new();
        host.answers["staged"][field] = json!(flag);
        host.answers["close"] = json!(field != "unchanged");
        let body = host.execute().unwrap();
        assert_eq!(host.calls, ["open","select","add","staged","close"]);
        assert_eq!(body["ok"], false);
        assert_eq!(body["indexPreserved"], field != "unchanged");
    }
}

#[test]
fn single_scoped_commit_reconciles_before_publishing() {
    let mut host = Fake::new();
    let body = host.execute().unwrap();
    assert_eq!(host.mask, "011");
    assert_eq!(host.calls, ["open","select","add","staged","record","head",
        "reconcile","publish","after","close"]);
    assert_eq!(body["ok"], true);
    assert_eq!(body["committed"], true);
    assert_eq!(body["indexReconciled"], true);
    assert_eq!(body["mutationEffect"], "applied");
}

#[test]
fn explicit_all_requires_complete_inventory_and_never_resets_paths() {
    let mut host = Fake::new();
    host.info["flags"] = json!("");
    host.info["addAll"] = json!(true);
    host.info["explicit"] = json!(false);
    host.info["opaque"] = json!(true);
    assert_eq!(host.execute().unwrap()["ok"], false);
    assert_eq!(host.calls, ["open","close"]);
    host.info["opaque"] = json!(false);
    host.calls.clear();
    assert_eq!(host.execute().unwrap()["ok"], true);
    assert_eq!(host.calls, ["open","select","add","staged","record","head",
        "publish","after","close"]);
}

#[test]
fn failure_after_record_is_not_retried_or_misreported_as_no_effect() {
    for failed in ["head","reconcile","publish","after"] {
        let mut host = Fake::new();
        host.answers[failed] = json!(false);
        let body = host.execute().unwrap();
        assert_eq!(body["ok"], false);
        assert_eq!(body["committed"], true);
        assert_eq!(body["mutationEffect"], "applied");
        assert_eq!(host.calls.iter().filter(|s| s.as_str() == "record").count(), 1);
        if failed == "reconcile" {
            assert!(!host.calls.iter().any(|s| s == "publish"));
        }
    }
    let mut host = Fake::new();
    host.answers["record"]["complete"] = json!(false);
    host.answers["close"] = json!(true);
    assert_eq!(host.execute().unwrap()["mutationEffect"], "unknown");
    assert_eq!(host.calls, ["open","select","add","staged","record","close"]);
    for failed in ["record","head","close"] {
        let mut host = Fake::new();
        host.dropped = Some(failed);
        assert_eq!(host.execute(), Err("DROPPED"));
        assert_eq!(host.calls.last().unwrap(), failed);
        assert_eq!(host.calls.iter().filter(|s| s.as_str() == "record").count(), 1);
    }
}

#[test]
fn revalidates_work_before_commit_and_after_acknowledged_close() {
    for stop in [2,6,12] {
        let mut host = Fake::new();
        let mut n = 0;
        let outcome = host.execute_verified(&mut || {
            n += 1;
            if n == stop { Err("STALE") } else { Ok(()) }
        });
        assert_eq!(outcome, Err("STALE"));
        assert_eq!(host.calls.last().unwrap(), match stop { 2 => "open", 6 => "staged", _ => "close" });
    }
}
