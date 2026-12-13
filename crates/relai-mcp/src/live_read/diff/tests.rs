use super::*;

struct Git {
    status: Value,
    stdout: String,
    prefixes: Vec<(usize, Option<Vec<u8>>)>,
    summaries: Value,
    calls: Vec<Value>,
}
impl EffectChannel for Git {
    fn started(&mut self) -> Result<(), &'static str> {
        panic!("must be started by the owner")
    }
    fn diff_probe(&mut self, probe: Value) -> Result<Value, &'static str> {
        self.calls.push(probe.clone());
        Ok(match probe["step"].as_str().unwrap() {
            "status" => self.status.clone(),
            "tracked" => json!({"stdout":self.stdout,"stderr":"","exitCode":0,"truncated":false}),
            "prefix" => {
                let (index, bytes) = self.prefixes.remove(0);
                assert_eq!(probe["index"], index);
                bytes.map_or(Value::Null, |mut b| {
                    let cap = probe["limit"].as_u64().unwrap() as usize;
                    let incomplete = b.len() > cap;
                    b.truncate(cap);
                    json!({"bytes":STANDARD.encode(&b),"incomplete":incomplete})
                })
            }
            "summaries" => self.summaries.clone(),
            _ => unreachable!(),
        })
    }
}
fn status(labels: &[&str]) -> Git {
    let entries: Vec<_> = labels
        .iter()
        .map(|name| {
            json!({"label":name,"sensitive":*name==".env",
        "entry":{"path":name,"raw":format!("?? {name}"),"indexStatus":"?","worktreeStatus":"?",
                 "owner":"session","untracked":true}})
        })
        .collect();
    Git {
        status: json!({"branch":"main","branchRaw":"## main","baselineSource":null,"aheadBehind":null,
        "filter":null,"taskPaths":null,"mixed":[],"uncertain":false,"inventory":labels,"entries":entries}),
        stdout: String::new(),
        prefixes: Vec::new(),
        summaries: json!([]),
        calls: Vec::new(),
    }
}
fn execute(git: &mut Git, args: Value, scope: &str) -> Result<Value, &'static str> {
    let result = run(
        git,
        "p",
        "/root",
        (scope == "task").then_some("w"),
        scope,
        args.as_object().unwrap(),
    )?;
    Ok(serde_json::from_str(result["diffJson"].as_str().unwrap()).unwrap())
}
fn digest(text: &str, sensitive: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{text}{sensitive}")))
}

#[test]
fn diff_uses_utf16_order_but_preserves_status_order_and_never_reads_sensitive_bytes() {
    let mut git = status(&["\u{e001}.bin", ".env", "😀.txt"]);
    git.prefixes = vec![(2, Some(b"A\r\nB\r\n".to_vec())), (0, Some(vec![1, 0, 2]))];
    git.summaries = json!([{"before":"absent","after":"available","beforeKeys":[],
        "afterKeys":[["ONE",false]],"malformedBefore":[],"malformedAfter":[2]}]);
    let result = execute(&mut git, json!({"redactSensitive":true}), "workspace").unwrap();
    assert_eq!(git.calls[1]["indices"], json!([2, 0]));
    assert_eq!(git.calls.last().unwrap()["indices"], json!([1]));
    assert_eq!(
        result["reviewedFiles"],
        json!([".env", "😀.txt", "\u{e001}.bin"])
    );
    assert_eq!(
        result["sessionChangedFiles"],
        json!(["\u{e001}.bin", ".env", "😀.txt"])
    );
    let text = result["diff"].as_str().unwrap();
    assert!(text.contains("+A\n+B\n"));
    assert!(!text.contains(".env"));
    assert!(text.contains("Binary files /dev/null and b/\u{e001}.bin differ\n"));
    let ordered = r#"[{"path":".env","classification":"environment","status":"modified","availability":"available","beforeAvailability":"absent","afterAvailability":"available","addedKeys":["ONE"],"removedKeys":[],"changedKeys":[],"malformedLinesBefore":[],"malformedLinesAfter":[2],"valuesReturned":false}]"#;
    assert_eq!(result["reviewHash"], digest(text, ordered));
}

#[test]
fn diff_decimal_display_marker_does_not_change_pre_display_digest() {
    let label = format!("{}/{}.txt", "p".repeat(226), "q".repeat(226));
    let mut git = status(&[&label]);
    git.prefixes = vec![(0, Some(vec![42; 40]))];
    let result = execute(&mut git, json!({"maxBytes":1000.5}), "workspace").unwrap();
    let text = result["diff"].as_str().unwrap();
    assert!(text.ends_with("\n[rel-ai-mcp diff truncated at 1000.5 bytes]"));
    assert_eq!(
        result["reviewHash"],
        digest(&text.replace("1000.5 bytes", "1000 bytes"), "[]")
    );
    assert_ne!(result["reviewHash"], digest(text, "[]"));
    assert_eq!(result["diffTruncated"], true);
}

#[test]
fn diff_staged_empty_task_never_asks_for_an_ambient_diff() {
    let mut git = status(&["ambient.txt"]);
    git.status["taskPaths"] = json!([]);
    let result = execute(&mut git, json!({"staged":true}), "task").unwrap();
    assert_eq!(result["reviewedFiles"], json!([]));
    assert_eq!(result["excludedWorkspaceFiles"], json!(["ambient.txt"]));
    assert_eq!(result["reviewHash"], digest("", "[]"));
    assert_eq!(git.calls[1]["full"], false);
    assert_eq!(git.calls[1]["indices"], json!([]));
    assert_eq!(git.calls.len(), 3);
}

#[test]
fn diff_missing_inventory_unavailable_prefix_and_sensitive_failure_do_not_infer_success() {
    let mut git = status(&["lost", ".env"]);
    git.status["inventory"] = Value::Null;
    git.prefixes = vec![(0, None)];
    git.summaries = json!([{"before":"absent","after":"unavailable"}]);
    let result = execute(&mut git, json!({"redactSensitive":true}), "workspace").unwrap();
    assert_eq!(result["errorCode"], "SENSITIVE_REVIEW_UNAVAILABLE");
    assert_eq!(result["ok"], false);
    assert_eq!(result["untrackedReadOmitted"], true);
    assert_eq!(result["excludedWorkspaceFilesComplete"], false);
    assert!(result.get("excludedWorkspaceFiles").is_none());
    assert!(result["sensitiveReview"][0].get("addedKeys").is_none());
}

#[test]
fn diff_env_keys_are_names_only_and_change_order_is_stable() {
    let mut git = status(&[".env"]);
    git.summaries = json!([{"before":"available","after":"available","beforeKeys":["A","B","C"],
        "afterKeys":[["D",false],["C",true],["A",false]],"malformedBefore":[],"malformedAfter":[]}]);
    let result = execute(&mut git, json!({"redactSensitive":true}), "workspace").unwrap();
    let summary = &result["sensitiveReview"][0];
    assert_eq!(summary["addedKeys"], json!(["D"]));
    assert_eq!(summary["removedKeys"], json!(["B"]));
    assert_eq!(summary["changedKeys"], json!(["C"]));
    git.summaries[0]["afterKeys"][0][0] = json!("D=unexpected");
    assert!(execute(&mut git, json!({"redactSensitive":true}), "workspace").is_err());
}

#[test]
fn diff_refuses_a_complete_host_result_and_a_scope_change() {
    let mut git = status(&["file"]);
    git.status["reviewHash"] = json!("host result");
    assert!(execute(&mut git, json!({}), "workspace").is_err());
    let mut git = status(&["file"]);
    git.status["taskPaths"] = json!([]);
    git.status["filter"] = json!("file");
    assert!(execute(&mut git, json!({"path":"file"}), "task").is_err());
    assert_eq!(git.calls.len(), 1);
    let mut git = status(&[".env"]);
    git.summaries = json!([{"before":"available","after":"available","valuesReturned":true}]);
    assert!(execute(&mut git, json!({"redactSensitive":true}), "workspace").is_err());
}
