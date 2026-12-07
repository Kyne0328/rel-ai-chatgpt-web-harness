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

#[test]
fn secondary_labels_are_local_read_only_and_never_primary_paths() {
    let temp = tempfile::tempdir().unwrap();
    let primary = temp.path().join("primary");
    let second = temp.path().join("second");
    std::fs::create_dir(&primary).unwrap();
    std::fs::create_dir(&second).unwrap();
    std::fs::write(primary.join("same.txt"), "first data").unwrap();
    std::fs::write(second.join("same.txt"), "second data").unwrap();
    std::fs::write(second.join("other.txt"), "not granted").unwrap();
    let sources = vec![primary.clone(), second.clone()];
    let labels = vec!["source:2/same.txt".into(), "same.txt".into()];
    let grant = ReadGrant::new_with_sources("w", &primary, &sources, labels).unwrap();
    let req = json!({"workspace":"w","paths":["source:2/same.txt","same.txt"]});
    let result = grant.call(req.as_object().unwrap(), false).unwrap();
    let rows = result["structuredContent"]["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["content"], "second data");
    assert_eq!(rows[0]["path"], "source:2/same.txt");
    assert!(
        rows[0]["writeHint"]
            .as_str()
            .unwrap()
            .contains("read-only context")
    );
    assert_eq!(rows[1]["content"], "first data");
    assert!(!grant.paths().contains("source:2/same.txt"));
    assert!(grant.read("source:2/same.txt").is_err());
    assert!(grant.call(req.as_object().unwrap(), true).is_err());
    for input in ["source:2/other.txt", "source:3/same.txt", "source:2"] {
        let req = json!({"workspace":"w","paths":[input]});
        assert!(grant.call(req.as_object().unwrap(), false).is_err());
    }
    let mut session = relai_read_action::StdioReadSession::new(&grant);
    assert!(
        session
            .call(
                json!({"workspace":"w","paths":["source:2/same.txt"],"asResource":true})
                    .as_object()
                    .unwrap()
            )
            .is_err()
    );
    assert!(
        ReadGrant::new_with_sources("w", &primary, &sources, vec!["source:2/.env".into()]).is_err()
    );
    assert!(
        ReadGrant::new_with_sources("w", &primary, &sources, vec!["source:3/same.txt".into()])
            .is_err()
    );
}

#[test]
fn explicitly_granted_live_directory_obeys_policy_without_granting_file_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    fs::create_dir(&docs).unwrap();
    for folder in ["nested", "node_modules", ".codex"] {
        fs::create_dir(docs.join(folder)).unwrap();
        fs::write(docs.join(folder).join("item.txt"), "ordinary").unwrap();
    }
    fs::create_dir_all(docs.join(".yarn/cache")).unwrap();
    fs::write(docs.join(".yarn/cache/package.txt"), "generated").unwrap();
    for (label, bytes) in [
        (".relaiignore", &b"/ignored.txt\r\n*.tmp # comment\n"[..]),
        (".env", &b"inert protected label"[..]),
        ("ignored.txt", &b"ignored"[..]),
        ("junk.tmp", &b"ignored"[..]),
        ("excluded.txt", &b"excluded"[..]),
        ("ä.txt", &b"umlaut"[..]),
        ("zeta.txt", &b"text"[..]),
        ("index", &b"text"[..]),
        ("blob", &b"\0\x00"[..]),
    ] {
        fs::write(docs.join(label), bytes).unwrap();
    }
    let grant = ReadGrant::new_local_stdio(
        "demo",
        dir.path(),
        &[],
        vec![],
        vec!["docs".into()],
        vec!["excluded.txt".into()],
    )
    .unwrap();
    let list = json!({"workspace":"demo","paths":["docs"]});
    let body = grant.call(list.as_object().unwrap(), false).unwrap();
    let row = &body["structuredContent"]["items"][0];
    assert_eq!(
        row["files"],
        json!([
            "docs/.relaiignore",
            "docs/ä.txt",
            "docs/index",
            "docs/nested/item.txt",
            "docs/zeta.txt"
        ])
    );
    assert_eq!(row["fileCount"], 5);
    assert_eq!(row["truncated"], false);
    assert_eq!(
        row["skipped"],
        json!([
            {"path":"docs/.codex","reason":"excluded by context policy"},
        {"path":"docs/.env","reason":"blocked sensitive path"},
        {"path":"docs/.yarn/cache","reason":"excluded generated/cache folder"},
            {"path":"docs/blob","reason":"binary-looking file"},
            {"path":"docs/excluded.txt","reason":"excluded by context policy"},
            {"path":"docs/ignored.txt","reason":"excluded by context policy"},
            {"path":"docs/junk.tmp","reason":"excluded by context policy"},
            {"path":"docs/node_modules","reason":"excluded generated/cache folder"}
        ])
    );
    assert!(grant.call(list.as_object().unwrap(), true).is_err());
    for path in [".", "docs/nested", "docs/index"] {
        let request = json!({"workspace":"demo","paths":[path]});
        assert!(grant.call(request.as_object().unwrap(), false).is_err());
    }
    let mut session = relai_read_action::StdioReadSession::new(&grant);
    assert!(!session.has_artifacts());
    let limited = json!({"workspace":"demo","paths":["docs"],"maxEntries":2});
    let small = session.call(limited.as_object().unwrap()).unwrap();
    assert_eq!(
        small["structuredContent"]["items"][0]["files"],
        json!(["docs/.relaiignore", "docs/ä.txt"])
    );
    assert_eq!(small["structuredContent"]["truncated"], true);
    fs::remove_file(docs.join(".relaiignore")).unwrap();
    fs::write(docs.join(".relaiignore"), vec![b'x'; 65_537]).unwrap();
    let skipped = session.call(list.as_object().unwrap()).unwrap();
    assert_eq!(skipped["isError"], true);
    assert_eq!(skipped["structuredContent"]["items"], json!([]));
    assert!(
        ReadGrant::new_local_stdio("demo", dir.path(), &[], vec![], vec![".".into()], vec![])
            .is_err()
    );
    assert!(
        ReadGrant::new_local_stdio(
            "demo",
            dir.path(),
            &[],
            vec!["docs".into()],
            vec!["docs".into()],
            vec![]
        )
        .is_err()
    );
}

#[test]
fn owned_path_names_select_the_pinned_grant_and_never_widen_it() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("configured");
    let unrelated = d.path().join("not granted");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&unrelated).unwrap();
    fs::write(root.join("note.txt"), "catalog entry").unwrap();
    fs::write(root.join("sibling.txt"), "not granted").unwrap();
    fs::write(unrelated.join("note.txt"), "unrelated file").unwrap();

    let configured = root.to_str().unwrap();
    let grant = ReadGrant::new("owned", &root, vec!["note.txt".into()])
        .unwrap()
        .with_owned_workspace_spellings([configured, ""]);
    let admitted = json!({"workspace":configured,"paths":["note.txt"]});
    for connector in [false, true] {
        let response = grant
            .call(admitted.as_object().unwrap(), connector)
            .unwrap();
        assert_eq!(response["structuredContent"]["workspace"], "owned");
        assert_eq!(
            response["structuredContent"]["items"][0]["content"],
            "catalog entry"
        );
        assert!(!response.to_string().contains(configured));
        let neighbor = json!({"workspace":configured,"paths":["sibling.txt"]});
        assert!(
            grant
                .call(neighbor.as_object().unwrap(), connector)
                .is_err()
        );
        for other in [unrelated.clone(), d.path().join("unavailable")] {
            let denied = json!({"workspace":other,"paths":["note.txt"]});
            assert_eq!(
                grant.call(denied.as_object().unwrap(), connector),
                Err("Read denied or file unavailable.")
            );
        }
    }
    let mut connection = relai_read_action::StdioReadSession::new(&grant);
    let request = json!({"workspace":configured,"paths":["note.txt"],"asResource":true});
    let result = connection.call(request.as_object().unwrap()).unwrap();
    assert_eq!(result["structuredContent"]["workspace"], "owned");
    let uri = result["structuredContent"]["resourceLink"]["uri"]
        .as_str()
        .unwrap();
    assert!(connection.redeem(uri).is_ok());
    let denied = json!({"workspace":unrelated,"paths":["note.txt"],"asResource":true});
    assert_eq!(
        connection.call(denied.as_object().unwrap()),
        Err("File resource unavailable.")
    );
}
