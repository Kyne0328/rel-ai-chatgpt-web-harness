#![cfg(target_os = "linux")]

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};

const FILE_BYTES: &[u8] = b"Rel.AI disposable first artifact\n";

struct Pipe {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

impl Pipe {
    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch private fixture");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self { child, stdout }
    }

    fn send(&mut self, frame: Value) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{frame}").unwrap();
        stdin.flush().unwrap();
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        assert_ne!(
            self.stdout.read_line(&mut line).unwrap(),
            0,
            "child closed its pipe"
        );
        line
    }

    fn receive(&mut self) -> Value {
        serde_json::from_str(&self.line()).expect("valid bounded fixture reply")
    }

    fn done(mut self) {
        drop(self.child.stdin.take());
        assert!(
            self.child.wait().unwrap().success(),
            "fixture process failed"
        );
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn native(
    config: &Path,
    home: &Path,
    role: &str,
    sequence: u64,
    fingerprint: &str,
    request: Value,
) -> (Pipe, String) {
    let id = format!("780762f4-57f8-4f43-a200-{sequence:012x}");
    let mut pipe = Pipe::spawn(
        Command::new(env!("CARGO_BIN_EXE_relai-mcp"))
            .args(["--installed-mcp-action", role])
            .env_clear()
            .env("REL_AI_MCP_CONFIG", config)
            .env("HOME", home),
    );
    pipe.send(
        json!({"version":2,"requestId":id,"principalFingerprint":fingerprint,
        "request":request}),
    );
    (pipe, id)
}
fn issue(path: &str) -> Value {
    json!({"method":"tools/call","tool":"relai_read",
        "arguments":{"workspace":"fixture","paths":[path],"asResource":true}})
}
fn resource(uri: &str) -> Value {
    json!({"method":"resources/read","uri":uri})
}
fn permit(pipe: &mut Pipe, id: &str) {
    pipe.send(json!({"version":2,"requestId":id,"runAdmitted":true}));
}

fn expired_owned_fixture_uri(key: &[u8], fingerprint: &str) -> String {
    // Only this test's newly created disposable key and authorized fixture.
    // No public clock override or ten-minute sleep is needed.
    let decoded = std::str::from_utf8(key).unwrap().trim();
    let derived = Sha256::digest([decoded.as_bytes(), b"\0relai-artifact-resource-v1"].concat());
    let owner = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &derived).unwrap());
    let mut payload = serde_json::to_vec(&json!({
        "v": 1, "w": "fixture", "p": "note.txt", "h": format!("{:x}", Sha256::digest(FILE_BYTES)),
        "s": FILE_BYTES.len(), "e": 0, "f": fingerprint,
    }))
    .unwrap();
    let mut iv = [0; 12];
    SystemRandom::new().fill(&mut iv).unwrap();
    let tag = owner
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut payload)
        .unwrap();
    let wire = [iv.as_slice(), tag.as_ref(), payload.as_slice()].concat();
    format!("relai://artifact/{}", URL_SAFE_NO_PAD.encode(wire))
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf, PathBuf) {
    let context = tempfile::tempdir().unwrap();
    let home = context.path().join("home");
    let workspace = context.path().join("project");
    let state = context.path().join("state");
    for path in [&home, &workspace, &state] {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }
    fs::write(workspace.join("note.txt"), FILE_BYTES).unwrap();
    let config_path = context.path().join("config.json");
    let config = json!({"version":7,"stateDir":state,
        "workspaces":{"fixture":{"path":workspace}},
        "telemetry":{"usageReportingEnabled":false,"diagnosticsEnabled":false}});
    fs::write(&config_path, config.to_string()).unwrap();
    (context, home, workspace, state, config_path)
}

#[test]
fn installed_search_bounds_only_its_matched_effect_and_keeps_full_batch_capacity() {
    fn as_limits(pid: u32) -> [u64; 2] {
        let limits = fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
        let mut values = limits
            .lines()
            .find_map(|line| line.strip_prefix("Max address space "))
            .unwrap()
            .split_ascii_whitespace();
        let mut next = || match values.next().unwrap() {
            "unlimited" => u64::MAX,
            n => n.parse().unwrap(),
        };
        [next(), next()]
    }
    let (_context, home, workspace, _, config_path) = fixture();
    let owner = URL_SAFE_NO_PAD.encode(Sha256::digest(b"local:trusted"));
    let mut corpus = "needle beta needle\n".repeat(21).into_bytes();
    corpus.extend_from_slice(b"\n\n\n\n\n\n\n\n");
    corpus.resize(8 * 1024 * 1024, b'x');
    fs::write(workspace.join("dialect.txt"), corpus).unwrap();

    // Hold a distinct ordinary child at Ready as an independent control.
    let (mut read, _) = native(&config_path, &home, "stdio", 100, &owner, issue("note.txt"));
    assert!(read.receive()["ready"].is_object());
    let inherited = as_limits(std::process::id());
    assert_eq!(as_limits(read.child.id()), inherited);
    let (mut search, id) = native(
        &config_path,
        &home,
        "authenticated-http",
        101,
        &owner,
        json!({"method":"tools/call","tool":"relai_search","arguments":{
            "workspace":"fixture","action":"text","mode":"auto","glob":"dialect.txt",
            "queries":["^needle(?= beta)","^needle(?! other)",r"^(needle) beta \1$","^needle beta needle$"]
        }}),
    );
    assert_eq!(search.receive()["ready"]["workspaceAlias"], "fixture");
    assert_eq!(as_limits(search.child.id()), inherited);
    permit(&mut search, &id);
    assert_eq!(search.receive()["running"], true);
    let ceiling = inherited[0].min(inherited[1]).min(768 * 1024 * 1024);
    for sequence in 1..=4 {
        // The existing ranking exchange is a deterministic live-child boundary,
        // not a sleep or a test-only production switch.
        let query = search.receive();
        assert_eq!(query["requestId"], id);
        assert_eq!(query["sequence"], sequence);
        assert_eq!(query["searchHints"]["labels"], json!(["dialect.txt"]));
        assert_eq!(as_limits(search.child.id()), [ceiling; 2]);
        assert_eq!(as_limits(read.child.id()), inherited);
        search.send(json!({"version":2,"requestId":id,"sequence":sequence,
            "searchHints":{"masks":[0],"reads":[],"scores":[]}}));
    }
    let out = search.receive();
    assert_eq!(out["value"]["ok"], true);
    assert_eq!(out["value"]["queryCount"], 4);
    for row in out["value"]["results"].as_array().unwrap() {
        assert_eq!(row["matchCount"], 21);
        assert_eq!(row["truncated"], false);
    }
    search.done();
    read.done(); // No Go was sent for this one.
}

#[test]
fn exact_cold_artifact_issuers_share_one_stock_key_and_never_rotate_existing() {
    let (_context, home, workspace, state, config_path) = fixture();
    let config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    let key = state.join("request-state.key");
    // Same stock local-admin principal for the affirmative legacy witness;
    // other scopes still get their own exact fingerprint, not this value.
    let owner = URL_SAFE_NO_PAD.encode(Sha256::digest(b"local:trusted"));
    let peer = URL_SAFE_NO_PAD.encode([0x34; 32]);

    let (mut bad, _) = native(
        &config_path,
        &home,
        "stdio",
        1,
        &owner,
        resource("relai://artifact/never-issued"),
    );
    assert_eq!(bad.receive()["errorCode"], "ARTIFACT_RESOURCE_UNAVAILABLE");
    bad.done();
    let (mut missing, id) = native(
        &config_path,
        &home,
        "stdio",
        2,
        &owner,
        issue("missing.txt"),
    );
    assert_eq!(missing.receive()["ready"]["workspaceAlias"], "fixture");
    permit(&mut missing, &id);
    assert_eq!(missing.receive()["running"], true);
    assert_eq!(missing.receive()["ok"], false);
    missing.done();
    assert!(
        !key.exists(),
        "misses and redemption must not initialize the key"
    );

    let mut issuers = [
        native(&config_path, &home, "stdio", 3, &owner, issue("note.txt")),
        native(
            &config_path,
            &home,
            "authenticated-http",
            4,
            &owner,
            issue("note.txt"),
        ),
        native(&config_path, &home, "stdio", 5, &owner, issue("note.txt")),
    ];
    for (pipe, id) in &mut issuers {
        let ready = pipe.receive();
        assert_eq!(ready["requestId"], *id);
        assert_eq!(ready["ready"]["workspaceAlias"], "fixture");
    }

    // Optional installed-transport producer from the exact updated Node
    // source. It sees the same real private state dir, not a copied key.
    let node = std::env::var_os("RELAI_REQUEST_KEY_NODE");
    let mut transitional = node.as_ref().map(|node| {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut process = Pipe::spawn(Command::new(node)
            .args(["--input-type=module", "-e", r#"
                import fs from 'node:fs';
                import crypto from 'node:crypto';
                import { requestStateKey } from './src/mcp/context.js';
                const config = JSON.parse(fs.readFileSync(process.argv[1], 'utf8'));
                process.stdout.write('ready\n');
                fs.readFileSync(0);
                const loaded = await requestStateKey(config);
                process.stdout.write(crypto.createHash('sha256').update(loaded, 'utf8').digest('hex') + '\n');
            "#]).arg(&config_path).current_dir(checkout).env_clear().env("HOME", &home));
        assert_eq!(process.line().trim(), "ready");
        process
    });
    assert!(!key.exists(), "Ready must have no key creation");
    for (pipe, id) in &mut issuers {
        permit(pipe, id);
    }
    if let Some(process) = transitional.as_mut() {
        drop(process.child.stdin.take()); // Wake the concurrent Node publication too.
    }
    let links: Vec<String> = issuers
        .into_iter()
        .map(|(mut pipe, _)| {
            assert_eq!(pipe.receive()["running"], true);
            let reply = pipe.receive();
            assert_eq!(reply["ok"], true, "a racing authorized issuer failed");
            let link = reply["value"]["resourceLink"]["uri"]
                .as_str()
                .unwrap()
                .to_owned();
            pipe.done();
            link
        })
        .collect();
    let before = fs::symlink_metadata(&key).unwrap();
    assert!(before.is_file() && before.mode() & 0o7777 == 0o600 && before.nlink() == 1);
    let published = fs::read(&key).unwrap();
    assert!(
        published.len() == 44
            && published[43] == b'\n'
            && URL_SAFE_NO_PAD
                .decode(&published[..43])
                .is_ok_and(|raw| raw.len() == 32)
    );
    assert_eq!(
        fs::read_dir(&state).unwrap().count(),
        1,
        "a staging key or backup remained"
    );
    if let Some(mut process) = transitional {
        let observed = process.line();
        let winner = format!("{:x}", Sha256::digest(&published[..43]));
        assert!(
            observed.trim() == winner,
            "Node did not reuse the same published key"
        );
        process.done();
    }

    for (i, link) in links.iter().enumerate() {
        let (mut read, _) = native(
            &config_path,
            &home,
            "stdio",
            10 + i as u64,
            &owner,
            resource(link),
        );
        let reply = read.receive();
        assert!(reply["value"]["contents"][0]["blob"] == STANDARD.encode(FILE_BYTES));
        read.done();
    }
    let (mut denied, _) = native(&config_path, &home, "stdio", 16, &peer, resource(&links[0]));
    let refusal = denied.receive();
    assert_eq!(refusal["errorCode"], "ARTIFACT_RESOURCE_UNAVAILABLE");
    assert!(refusal.get("value").is_none());
    denied.done();

    // Exercise the unchanged old key reader and token implementation
    // against this very same existing key, never race a pre-change writer.
    if let (Some(node), Some(legacy)) = (node, std::env::var_os("RELAI_REQUEST_KEY_LEGACY_SOURCE"))
    {
        let mut stock = Pipe::spawn(Command::new(node)
            .args(["--input-type=module", "-e", r#"
                import fs from 'node:fs';
                import { readArtifactResource } from './src/artifactResources.js';
                const {config, uri, expected} = JSON.parse(fs.readFileSync(0, 'utf8'));
                const result = await readArtifactResource(config, uri, { principal:'local:trusted' });
                if (result.contents?.[0]?.blob !== expected || result.cacheScope !== 'private') process.exit(2);
                process.stdout.write('legacy-live-key-ok\n');
            "#]).current_dir(legacy).env_clear().env("HOME", &home));
        stock
            .send(json!({"config":config, "uri":links[0], "expected":STANDARD.encode(FILE_BYTES)}));
        drop(stock.child.stdin.take());
        assert_eq!(stock.line().trim(), "legacy-live-key-ok");
        stock.done();
    }
    let after = fs::symlink_metadata(&key).unwrap();
    assert_eq!(
        (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec()
        ),
        (after.dev(), after.ino(), after.ctime(), after.ctime_nsec()),
        "existing key was replaced"
    );
    assert!(
        fs::read(&key).unwrap() == published,
        "existing key bytes were altered"
    );

    // Same valid artifact to its owner and another verified stdio principal.
    // Stale and expired are meaningful only to the current linked owner.
    let expired = expired_owned_fixture_uri(&published, &owner);
    fs::write(
        workspace.join("note.txt"),
        b"Different private fixture bytes",
    )
    .unwrap();
    for (sequence, fingerprint, uri, expected) in [
        (
            30,
            owner.as_str(),
            links[0].as_str(),
            "ARTIFACT_RESOURCE_STALE",
        ),
        (
            31,
            peer.as_str(),
            links[0].as_str(),
            "ARTIFACT_RESOURCE_UNAVAILABLE",
        ),
        (
            32,
            owner.as_str(),
            expired.as_str(),
            "ARTIFACT_RESOURCE_EXPIRED",
        ),
        (
            33,
            peer.as_str(),
            expired.as_str(),
            "ARTIFACT_RESOURCE_UNAVAILABLE",
        ),
        (
            34,
            owner.as_str(),
            "relai://artifact/invented",
            "ARTIFACT_RESOURCE_UNAVAILABLE",
        ),
    ] {
        let (mut refuse, request_id) = native(
            &config_path,
            &home,
            "stdio",
            sequence,
            fingerprint,
            resource(uri),
        );
        assert_eq!(
            refuse.receive(),
            json!({
                "version":2, "requestId":request_id, "ok":false, "errorCode":expected
            })
        );
        refuse.done();
    }
    fs::remove_file(workspace.join("note.txt")).unwrap();
    let (mut gone, _) = native(
        &config_path,
        &home,
        "authenticated-http",
        35,
        &owner,
        resource(&links[0]),
    );
    assert_eq!(gone.receive()["errorCode"], "ARTIFACT_RESOURCE_UNAVAILABLE");
    gone.done();

    // Replaced/invalid state must not sound successful or publish another key.
    fs::write(&key, b"short fixture, not a valid key").unwrap();
    let (mut broken, _) = native(
        &config_path,
        &home,
        "stdio",
        20,
        &owner,
        resource(&links[0]),
    );
    let refusal = broken.receive();
    assert_eq!(refusal["ok"], false);
    assert!(refusal.get("value").is_none());
    broken.done();
    let (mut failed, id) = native(&config_path, &home, "stdio", 21, &owner, issue("note.txt"));
    assert_eq!(failed.receive()["ready"]["workspaceAlias"], "fixture");
    permit(&mut failed, &id);
    assert_eq!(failed.receive()["running"], true);
    assert_eq!(failed.receive()["ok"], false);
    failed.done();
    assert!(fs::read(&key).unwrap() == b"short fixture, not a valid key");
}
