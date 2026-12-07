#![cfg(target_os = "linux")]
use relai_read_action::ReadGrant;
use serde_json::json;
use std::fs;

#[test]
fn public_read_uses_only_host_selected_grant_and_preserves_file_order() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/a.txt"), "one\r\ntwo\n").unwrap();
    fs::write(dir.path().join("b.txt"), "B\n").unwrap();
    fs::write(dir.path().join("other.txt"), "not granted").unwrap();
    let grant = ReadGrant::new(
        "demo",
        dir.path(),
        vec!["docs/a.txt".into(), "b.txt".into()],
    )
    .unwrap();
    assert_eq!(grant.tool(false)["name"], "relai_read");
    let request = json!({"workspace":"demo","paths":["b.txt","docs/a.txt"],"guidanceMode":"none"});
    let response = grant.call(request.as_object().unwrap(), false).unwrap();
    assert_eq!(response["isError"], false);
    let body = &response["structuredContent"];
    assert_eq!(body["requestedCount"], 2);
    assert_eq!(body["returnedCount"], 2);
    assert_eq!(body["items"][0]["content"], "B\n");
    assert_eq!(body["items"][1]["content"], "one\r\ntwo\n");
    for forbidden in [
        json!({"workspace":"other","paths":["b.txt"]}),
        json!({"workspace":"demo","paths":["other.txt"]}),
    ] {
        assert!(grant.call(forbidden.as_object().unwrap(), false).is_err());
    }
    assert!(grant.read("other.txt").is_err());
    assert!(
        grant
            .with_stable_read("other.txt", 1024, |_, _| -> std::io::Result<()> {
                panic!("ungranted path reached observer")
            })
            .is_err()
    );
}

#[test]
fn missing_granted_item_remains_a_partial_read_not_another_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("good.txt"), "ok").unwrap();
    let grant = ReadGrant::new(
        "demo",
        dir.path(),
        vec!["absent.txt".into(), "good.txt".into()],
    )
    .unwrap();
    let request =
        json!({"workspace":"demo","paths":["absent.txt","good.txt"],"guidanceMode":"none"});
    let response = grant.call(request.as_object().unwrap(), false).unwrap();
    let body = &response["structuredContent"];
    assert_eq!(body["partial"], true);
    assert_eq!(body["items"][0]["content"], "ok");
    assert_eq!(
        body["skipped"][0],
        json!({"path":"absent.txt","reason":"unavailable"})
    );
}

#[test]
fn project_skill_requires_a_preselected_local_manifest_and_never_runs_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = ".agents/skills/sample/SKILL.md";
    let path = dir.path().join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = "---\nname: example\ndescription: Test note\n---\nSynthetic inert text.\n";
    fs::write(&path, body).unwrap();
    let grant = ReadGrant::new("demo", dir.path(), vec![file.into()]).unwrap();
    let request = json!({"workspace":"demo","skill":"example"});
    let arguments = request.as_object().unwrap();
    let result = grant.call(arguments, false).unwrap();
    let row = &result["structuredContent"]["items"][0];
    assert_eq!(row["type"], "skill");
    assert_eq!(row["path"], file);
    assert_eq!(row["name"], "example");
    assert_eq!(row["content"], body);
    assert_eq!(
        grant.tool(false)["inputSchema"]["properties"]["skill"]["type"],
        "string"
    );
    assert!(grant.call(arguments, true).is_err());
    assert!(
        grant.tool(true)["inputSchema"]["properties"]
            .get("skill")
            .is_none()
    );
    let other = ReadGrant::new("demo", dir.path(), vec!["another.txt".into()]).unwrap();
    assert!(other.call(arguments, false).is_err());
    assert!(
        other.tool(false)["inputSchema"]["properties"]
            .get("skill")
            .is_none()
    );
}
