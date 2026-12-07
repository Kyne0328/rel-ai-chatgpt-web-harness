#![cfg(target_os = "macos")]

use relai_mcp::{CAPS_KEY, INFO_KEY, VERSION_KEY, protocol};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    path::Path,
    process::{Child, Command, Stdio},
};

fn frame(id: u32, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        VERSION_KEY: protocol::VERSION,
        INFO_KEY: {"name":"isolated-macos-read-fixture","version":"1"},
        CAPS_KEY: {},
    });
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

fn read(id: u32, workspace: Value, path: &str) -> Value {
    frame(
        id,
        "tools/call",
        json!({"name":"relai_read","arguments":{"workspace":workspace,"paths":[path],
        "startLine":2,"endLine":2,"maxBytes":1000,"guidanceMode":"none"}}),
    )
}

fn spawn(config: &Path, home: &Path, grant: Option<(&str, &[&str])>) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relai-mcp"));
    cmd.args(["--stdio", "--config"])
        .arg(config)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some((alias, labels)) = grant {
        cmd.env("REL_AI_MCP_READ_WORKSPACE", alias).env(
            "REL_AI_MCP_READ_PATHS",
            serde_json::to_string(labels).unwrap(),
        );
    }
    cmd.spawn().unwrap()
}

fn ask(child: &mut Child, output: &mut impl BufRead, message: Value) -> Value {
    writeln!(child.stdin.as_mut().unwrap(), "{message}").unwrap();
    let mut line = String::new();
    if output.read_line(&mut line).unwrap() == 0 {
        // The application only sees disposable config, paths and stdin in
        // this test. Report its bounded diagnostic, not the environment.
        child.stdin.take();
        let mut stderr = Vec::new();
        if let Some(pipe) = child.stderr.take() {
            let _ = pipe.take(1024).read_to_end(&mut stderr);
        }
        let status = child.wait().unwrap();
        panic!(
            "native macOS fixture closed before reply: id={} method={}, status={status}, stderr={}",
            message["id"],
            message["method"],
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], message["id"]);
    reply
}

fn refused(reply: Value) {
    assert!(
        reply["error"].is_object() || reply["result"]["isError"] == true,
        "{reply}"
    );
    assert!(
        reply["result"]["structuredContent"]["items"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{reply}"
    );
}

fn finish(mut child: Child) {
    child.stdin.take();
    let status = child.wait_with_output().unwrap();
    assert!(status.status.success(), "{:?}", status.stderr);
    assert!(status.stderr.is_empty());
}

#[test]
fn native_stdio_reads_only_owner_issued_regular_files_and_rejects_root_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let project = home.join("project");
    let outside = home.join("outside");
    fs::create_dir_all(project.join("docs")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(
        project.join("docs/owned.txt"),
        b"first\r\nexact owner file\r\n",
    )
    .unwrap();
    fs::write(project.join("ungranted.txt"), b"ungranted-sentinel").unwrap();
    fs::write(outside.join("sentinel.txt"), b"outside-sentinel").unwrap();
    fs::write(project.join("big.txt"), vec![b'x'; 96 * 1024 + 1]).unwrap();
    fs::write(project.join("writable.txt"), b"untrusted-sentinel").unwrap();
    fs::set_permissions(
        project.join("writable.txt"),
        fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    symlink(outside.join("sentinel.txt"), project.join("leaf.txt")).unwrap();
    symlink(&outside, project.join("through")).unwrap();
    fs::hard_link(outside.join("sentinel.txt"), project.join("hardlink.txt")).unwrap();
    let socket_path = project.join("pipe.sock");
    let _socket = UnixListener::bind(&socket_path).unwrap();
    let redirect = home.join("redirect");
    symlink(&project, &redirect).unwrap();

    let conf = home.join("config.json");
    let bytes = serde_json::to_vec(&json!({"version":7,"workspaces":{
        "owner":{"path":project},"outside":{"path":outside},"redirect":{"path":redirect}
    }}))
    .unwrap();
    fs::write(&conf, &bytes).unwrap();

    let mut child = spawn(
        &conf,
        &home,
        Some((
            "owner",
            &[
                "docs/owned.txt",
                "leaf.txt",
                "through/sentinel.txt",
                "hardlink.txt",
                "big.txt",
                "writable.txt",
                "pipe.sock",
            ],
        )),
    );
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let tools = ask(&mut child, &mut output, frame(1, "tools/list", json!({})));
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "relai_read");
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["asResource"]["const"],
        false
    );
    let reply = ask(
        &mut child,
        &mut output,
        read(2, json!("owner"), "docs/owned.txt"),
    );
    let item = &reply["result"]["structuredContent"]["items"][0];
    assert_eq!(item["content"], "exact owner file\r\n");
    assert_eq!(
        item["lineRange"],
        json!({"startLine":2,"endLine":2,"totalLines":3})
    );
    for (i, path) in [
        "leaf.txt",
        "through/sentinel.txt",
        "hardlink.txt",
        "big.txt",
        "writable.txt",
        "pipe.sock",
        "ungranted.txt",
        "../outside/sentinel.txt",
        "docs",
    ]
    .iter()
    .enumerate()
    {
        let rejected = ask(
            &mut child,
            &mut output,
            read(3 + i as u32, json!("owner"), path),
        );
        for forbidden in [
            "outside-sentinel",
            "ungranted-sentinel",
            "untrusted-sentinel",
        ] {
            assert!(!rejected.to_string().contains(forbidden));
        }
        refused(rejected);
    }
    refused(ask(
        &mut child,
        &mut output,
        read(13, json!("outside"), "docs/owned.txt"),
    ));
    refused(ask(
        &mut child,
        &mut output,
        read(14, json!(project), "docs/owned.txt"),
    ));
    assert_eq!(
        ask(
            &mut child,
            &mut output,
            frame(15, "resources/list", json!({}))
        )["result"]["resources"],
        json!([])
    );
    let old = home.join("original");
    fs::rename(&project, &old).unwrap();
    fs::create_dir_all(project.join("docs")).unwrap();
    fs::write(project.join("docs/owned.txt"), b"replacement-sentinel").unwrap();
    let changed = ask(
        &mut child,
        &mut output,
        read(16, json!("owner"), "docs/owned.txt"),
    );
    assert!(!changed.to_string().contains("replacement-sentinel"));
    refused(changed);
    finish(child);

    let redirected = spawn(&conf, &home, Some(("redirect", &["docs/owned.txt"])))
        .wait_with_output()
        .unwrap();
    assert!(!redirected.status.success());
    assert!(redirected.stdout.is_empty());
    let mut metadata = spawn(&conf, &home, None);
    let mut output = BufReader::new(metadata.stdout.take().unwrap());
    assert_eq!(
        ask(
            &mut metadata,
            &mut output,
            frame(20, "tools/list", json!({}))
        )["result"]["tools"],
        json!([])
    );
    refused(ask(
        &mut metadata,
        &mut output,
        read(21, json!("owner"), "docs/owned.txt"),
    ));
    finish(metadata);
    assert_eq!(fs::read(&conf).unwrap(), bytes);
    assert_eq!(
        fs::read(old.join("docs/owned.txt")).unwrap(),
        b"first\r\nexact owner file\r\n"
    );
    assert_eq!(
        fs::read(outside.join("sentinel.txt")).unwrap(),
        b"outside-sentinel"
    );
}
