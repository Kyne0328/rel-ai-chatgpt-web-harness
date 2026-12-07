#![cfg(windows)]

use relai_mcp::{CAPS_KEY, INFO_KEY, VERSION_KEY, protocol};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::windows::fs::symlink_dir,
    path::Path,
    process::{Command, Output, Stdio},
};

fn ask(id: usize, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        VERSION_KEY: protocol::VERSION,
        INFO_KEY: {"name":"isolated-windows-read-fixture","version":"1"},
        CAPS_KEY: {},
    });
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

fn read(id: usize, arguments: Value) -> Value {
    ask(
        id,
        "tools/call",
        json!({"name":"relai_read","arguments":arguments}),
    )
}

fn exchange(config: &Path, cwd: &Path, grant: Option<(&str, &[&str])>, frames: &[Value]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_relai-mcp"));
    command
        .args(["--stdio", "--config"])
        .arg(config)
        .current_dir(cwd)
        .env_clear()
        .env("USERPROFILE", cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(system) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system);
    }
    if let Some((alias, labels)) = grant {
        command.env("REL_AI_MCP_READ_WORKSPACE", alias);
        command.env(
            "REL_AI_MCP_READ_PATHS",
            serde_json::to_string(labels).unwrap(),
        );
    }
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in frames {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn assert_refused(row: &Value) {
    assert!(
        row["error"].is_object() || row["result"]["isError"] == true,
        "{row}"
    );
    assert!(
        row["result"]["structuredContent"]["items"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{row}"
    );
}

#[test]
fn windows_read_stdio_returns_only_explicit_files_under_the_pinned_configured_root() {
    let temp = tempfile::tempdir().unwrap();
    let temp = temp.path().canonicalize().unwrap();
    let project = temp.join("owned-project");
    let cwd = temp.join("unrelated-process-cwd");
    let other = temp.join("other-workspace");
    fs::create_dir_all(project.join("docs")).unwrap();
    fs::create_dir_all(cwd.join("docs")).unwrap();
    fs::create_dir_all(&other).unwrap();
    let expected = b"first\r\nonly granted line\r\nthird\n";
    fs::write(project.join("docs/allowed.txt"), expected).unwrap();
    fs::write(project.join("docs/not-granted.txt"), b"not-granted-marker").unwrap();
    fs::write(cwd.join("docs/allowed.txt"), b"cwd-decoy-marker").unwrap();
    fs::write(other.join("outside.txt"), b"other-workspace-marker").unwrap();
    let oversized = vec![b'x'; 96 * 1024 + 1];
    fs::write(project.join("oversized.txt"), &oversized).unwrap();
    symlink_dir(&other, project.join("junction-surrogate")).unwrap();
    let linked_root = temp.join("redirected-root");
    symlink_dir(&project, &linked_root).unwrap();
    let config = temp.join("config.json");
    let bytes = serde_json::to_vec(&json!({
        "version": 7, "workspaces": {
            "owner": {"path":project}, "other": {"path":other}, "linked": {"path":linked_root},
        }
    }))
    .unwrap();
    fs::write(&config, &bytes).unwrap();

    let requests = [
        ask(1, "tools/list", json!({})),
        read(
            2,
            json!({"workspace":"owner","paths":["docs/allowed.txt"],
            "startLine":2,"endLine":2,"maxBytes":1000,"guidanceMode":"none"}),
        ),
        read(3, json!({"workspace":"other","paths":["docs/allowed.txt"]})),
        read(4, json!({"workspace":project,"paths":["docs/allowed.txt"]})),
        read(
            5,
            json!({"workspace":"owner","paths":["docs/not-granted.txt"]}),
        ),
        read(
            6,
            json!({"workspace":"owner","paths":["junction-surrogate/outside.txt"]}),
        ),
        read(7, json!({"workspace":"owner","paths":["oversized.txt"]})),
        read(8, json!({"workspace":"owner","paths":["docs"]})),
        read(
            9,
            json!({"workspace":"owner","paths":["docs/allowed.txt"],"asResource":true}),
        ),
        ask(10, "resources/list", json!({})),
        read(
            11,
            json!({"workspace":"owner","paths":["docs/allowed.txt"],"startLine":3,"endLine":2}),
        ),
    ];
    let output = exchange(
        &config,
        &cwd,
        Some((
            "owner",
            &[
                "docs/allowed.txt",
                "junction-surrogate/outside.txt",
                "oversized.txt",
            ],
        )),
        &requests,
    );
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let transcript = String::from_utf8(output.stdout).unwrap();
    assert!(transcript.len() < 32_768);
    for never in [
        "cwd-decoy-marker",
        "not-granted-marker",
        "other-workspace-marker",
    ] {
        assert!(!transcript.contains(never));
    }
    let rows: Vec<Value> = transcript
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), requests.len());
    for (row, q) in rows.iter().zip(&requests) {
        assert_eq!(row["id"], q["id"]);
    }
    let tools = rows[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "relai_read");
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["asResource"]["const"],
        false
    );
    assert!(
        tools[0]["inputSchema"]["properties"]
            .get("maxEntries")
            .is_none()
    );
    let read = &rows[1]["result"]["structuredContent"]["items"][0];
    assert_eq!(read["path"], "docs/allowed.txt");
    assert_eq!(read["content"], "only granted line\r\n");
    assert_eq!(
        read["lineRange"],
        json!({"startLine":2,"endLine":2,"totalLines":4})
    );
    for row in &rows[2..9] {
        assert_refused(row);
    }
    assert_eq!(rows[9]["result"]["resources"], json!([]));
    assert_refused(&rows[10]);

    let none = exchange(&config, &cwd, None, &requests[..2]);
    assert!(none.status.success());
    let no_grant: Vec<Value> = String::from_utf8(none.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(no_grant[0]["result"]["tools"], json!([]));
    assert_refused(&no_grant[1]);

    // Stay in the isolated fixture. Bad startup scopes never advertise a tool.
    let linked = exchange(&config, &cwd, Some(("linked", &["docs/allowed.txt"])), &[]);
    assert!(!linked.status.success());
    assert!(linked.stdout.is_empty());
    assert_eq!(fs::read(&config).unwrap(), bytes);
    assert_eq!(
        fs::read(project.join("docs/allowed.txt")).unwrap(),
        expected
    );
    assert_eq!(fs::read(project.join("oversized.txt")).unwrap(), oversized);
    assert_eq!(
        fs::read(cwd.join("docs/allowed.txt")).unwrap(),
        b"cwd-decoy-marker"
    );
    assert_eq!(
        fs::read(other.join("outside.txt")).unwrap(),
        b"other-workspace-marker"
    );
    assert!(
        fs::symlink_metadata(project.join("junction-surrogate"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn windows_file_grant_cannot_rebind_after_workspace_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let temp = temp.path().canonicalize().unwrap();
    let old = temp.join("workspace");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("sample.txt"), b"original-owned-file").unwrap();
    let grant =
        relai_read_action::ReadGrant::new("owner", &old, vec!["sample.txt".into()]).unwrap();
    let retired = temp.join("retired-workspace");
    fs::rename(&old, &retired).unwrap();
    fs::create_dir(&old).unwrap();
    fs::write(old.join("sample.txt"), b"replacement-marker").unwrap();
    let request = json!({"workspace":"owner","paths":["sample.txt"]});
    let result = grant
        .call_windows_stdio(request.as_object().unwrap())
        .unwrap();
    assert_eq!(result["isError"], true);
    assert!(!result.to_string().contains("replacement-marker"));
    assert_eq!(
        fs::read(retired.join("sample.txt")).unwrap(),
        b"original-owned-file"
    );
    assert_eq!(
        fs::read(old.join("sample.txt")).unwrap(),
        b"replacement-marker"
    );
}
