#![cfg(target_os = "linux")]

use relai_mcp::{
    CAPS_KEY, INFO_KEY, ReadConnection, VERSION_KEY,
    live_read::{
        LiveRead, LiveReadProfile, ReadPreparation, ReadStart, WorkSettlementAck, open_live_profile,
    },
    protocol,
};
use relai_work::read_authority::{Connection, PENDING_PREFIX, SEAL_PREFIX};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
};

const OWNER: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
const PEER: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI";
const WORK: &str = "work_fixture_01";
const OUTPUT: &str = "spill_abcdefghijklmnopqrst";
const FIXTURE_KEY: &str = "synthetic-request-state-key-for-artifacts-only";


struct ProcessHomeGuard {
    home: Option<std::ffi::OsString>,
    config: Option<std::ffi::OsString>,
}

impl ProcessHomeGuard {
    fn set(home: &std::path::Path, config: &std::path::Path) -> Self {
        let previous = Self {
            home: std::env::var_os("HOME"),
            config: std::env::var_os("REL_AI_MCP_CONFIG"),
        };
        // This integration test is one process-local Linux owner. The guard
        // restores both selections even if an assertion unwinds.
        unsafe {
            std::env::set_var("HOME", home);
            std::env::set_var("REL_AI_MCP_CONFIG", config);
        }
        previous
    }
}

impl Drop for ProcessHomeGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
            match &self.config {
                Some(value) => std::env::set_var("REL_AI_MCP_CONFIG", value),
                None => std::env::remove_var("REL_AI_MCP_CONFIG"),
            }
        }
    }
}

fn frame(id: u64, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
        "name":"relai_read","arguments":args,"_meta":{
        VERSION_KEY:protocol::VERSION, INFO_KEY:{"name":"owned-work-read-fixture","version":"1"},CAPS_KEY:{}}
    }})
}

fn publish(db: &mut Connection, stamp: i64, status: &str) {
    publish_scope(db, stamp, status, "fixture", None);
}

fn publish_scope(
    db: &mut Connection,
    stamp: i64,
    status: &str,
    workspace: &str,
    plan: Option<Value>,
) -> String {
    let mut row = json!({"version":3,"id":WORK,"taskId":WORK,"sessionId":WORK,
        "principalFingerprint":OWNER,"workspace":workspace,"status":status});
    if let Some(plan) = plan {
        row["plan"] = plan;
    }
    let payload = row.to_string();
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT INTO task_history VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE
        SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload",
        (WORK, stamp, payload.as_str()),
    )
    .unwrap();
    tx.execute(
        "INSERT INTO task_history_summaries VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE
        SET updated_at_ms=excluded.updated_at_ms,status=excluded.status,payload=excluded.payload,
            workspace=excluded.workspace",
        (WORK, stamp, status, workspace, payload.as_str()),
    )
    .unwrap();
    let key = format!("{SEAL_PREFIX}{WORK}");
    let digest = format!("{:x}", Sha256::digest(payload.as_bytes()));
    let seal = format!("v1:{stamp}:{digest}");
    tx.execute(
        "INSERT INTO state_meta VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [&key, &seal],
    )
    .unwrap();
    tx.commit().unwrap();
    digest
}

fn put_spill(profile: &std::path::Path, owner: &str, leaf: &str, bytes: &[u8]) {
    let namespace = format!("{:x}", Sha256::digest(owner.as_bytes()));
    let shelf = profile.join("output-spills").join(&namespace[..32]);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&shelf)
        .unwrap();
    let log = shelf.join(format!("{leaf}.log"));
    fs::write(&log, bytes).unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
}

// Optional differential against the already-installed stock npm launcher.
// This is an oracle, not an installed promotion of the canonical Rust route.
fn compare_stock(
    owned: &std::path::Path,
    config: &Value,
    args: &Value,
    actual: &Value,
    native: &LiveReadProfile,
    aliases: &std::collections::BTreeSet<String>,
) {
    use std::{
        io::{BufRead, BufReader, Write},
        path::Path,
        process::{Child, Command, Stdio},
    };
    let Some(entry) = std::env::var_os("RELAI_STOCK_READ_STDIO") else {
        return;
    };
    let node_bin = std::env::var_os("RELAI_STOCK_READ_NODE").expect("pinned Node bin");
    let entry = Path::new(&entry);
    assert!(entry.is_absolute() && entry.ends_with("node_modules/.bin/rel-ai-mcp"));
    assert!(
        fs::symlink_metadata(entry)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let node_bin = Path::new(&node_bin);
    assert!(node_bin.is_absolute());
    let home = owned.join("stock-home");
    let state = owned.join("stock-state");
    for dir in [&home, &state] {
        fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
    }
    let stock_key = state.join("request-state.key");
    fs::write(&stock_key, FIXTURE_KEY).unwrap();
    fs::set_permissions(&stock_key, fs::Permissions::from_mode(0o600)).unwrap();
    let config_path = owned.join("stock-config.json");
    let mut config = config.clone();
    config["stateDir"] = json!(state);
    config["version"] = json!(7);
    config["telemetry"] = json!({"usageReportingEnabled":false, "diagnosticsEnabled":false,
        "endpoint":""});
    fs::write(&config_path, config.to_string()).unwrap();
    struct ScopedChild(Child);
    impl Drop for ScopedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = ScopedChild(
        Command::new(node_bin.join("node"))
            .arg(entry)
            .env_clear()
            .current_dir(owned)
            .env("PATH", format!("{}:/usr/bin:/bin", node_bin.display()))
            .env("HOME", home)
            .env("TMPDIR", owned)
            .env("LC_ALL", "C")
            .env("REL_AI_MCP_ISOLATED", "1")
            .env("REL_AI_MCP_DISABLE_UPDATE_CHECK", "1")
            .env("REL_AI_REDUCED_BACKGROUND_WORK", "1")
            .env("REL_AI_MCP_CONFIG", config_path)
            .env("REL_AI_MCP_STATE_DIR", state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut send = child.0.stdin.take().unwrap();
    let mut recv = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let mut rpc = |msg: Value| -> Value {
        writeln!(send, "{msg}").unwrap();
        let id = msg["id"].clone();
        loop {
            let next: Value =
                serde_json::from_str(&recv.next().expect("stock closed").unwrap()).unwrap();
            if next["id"] == id {
                return next;
            }
        }
    };
    let mut discovery = frame(91, json!({}));
    discovery["method"] = json!("server/discover");
    discovery["params"]
        .as_object_mut()
        .unwrap()
        .retain(|key, _| key == "_meta");
    assert!(rpc(discovery)["result"]["capabilities"]["tools"].is_object());
    let receipt = rpc(frame(92, args.clone()));
    let mut expected = receipt["result"]["structuredContent"].clone();
    assert!(expected.is_object(), "stock Read failed: {receipt}");
    // The surrounding Node gateway appends generic activity metadata; verify
    // the actual action fields against the same files/order independently.
    expected.as_object_mut().unwrap().remove("timeline");
    assert_eq!(&expected, actual);

    let full = json!({"workspace":"fixture","guidanceMode":"full","maxBytes":1000,
        "ranges":[{"path":"large-text.js","startLine":2,"endLine":2},
                  {"path":"large-text.js","startLine":1,"endLine":1}]});
    let expected = rpc(frame(129, full.clone()));
    let mut expected = expected["result"]["structuredContent"].clone();
    expected
        .as_object_mut()
        .expect("stock large full Read succeeded")
        .remove("timeline");
    let actual = native
        .call_read(full.as_object().unwrap(), OWNER, aliases, false)
        .unwrap();
    assert_eq!(expected, actual["structuredContent"]);

    let outside = owned.join("outside");
    for (i, args) in [
        json!({"root":outside,"paths":["sample.txt"],"guidanceMode":"none"}),
        json!({"ranges":[{"path":outside.join("sample.txt"),"startLine":2,"endLine":2}],"guidanceMode":"none"}),
        json!({"root":outside,"paths":["listing","alias.txt"],"guidanceMode":"none"}),
    ].into_iter().enumerate() {
        let stock = rpc(frame(130 + i as u64, args.clone()));
        let mut expected = stock["result"]["structuredContent"].clone();
        expected.as_object_mut().expect("stock direct Read succeeded").remove("timeline");
        let actual = native.call_read(args.as_object().unwrap(), OWNER, aliases, false).unwrap();
        assert_eq!(expected, actual["structuredContent"]);
    }

    // The released npm process genuinely issues and redeems these links.
    // Decode only its disposable test claim to learn the random stdio
    // fingerprint minted by this specific stock connection.
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let issue_args =
        json!({"workspace":"fixture","paths":["source:2/guide.txt"],"asResource":true});
    let stock_link = rpc(frame(93, issue_args.clone()));
    let stock_uri = stock_link["result"]["structuredContent"]["resourceLink"]["uri"]
        .as_str()
        .expect("stock issue result");
    let wire = URL_SAFE_NO_PAD
        .decode(stock_uri.strip_prefix("relai://artifact/").unwrap())
        .unwrap();
    let nonce = Nonce::assume_unique_for_key(wire[..12].try_into().unwrap());
    let mut message = wire[28..].to_vec();
    message.extend_from_slice(&wire[12..28]);
    let key = Sha256::digest([FIXTURE_KEY.as_bytes(), b"\0relai-artifact-resource-v1"].concat());
    let aead = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_slice()).unwrap());
    let payload: Value = serde_json::from_slice(
        aead.open_in_place(nonce, Aad::empty(), &mut message)
            .unwrap(),
    )
    .unwrap();
    let minted = payload["f"].as_str().unwrap();
    let redeemed = native.read_resource(stock_uri, minted, aliases).unwrap();
    let native_link = native
        .call_read(issue_args.as_object().unwrap(), minted, aliases, false)
        .unwrap();
    let native_uri = native_link["structuredContent"]["resourceLink"]["uri"]
        .as_str()
        .unwrap();
    let native_body = &native_link["structuredContent"]["items"][0];
    let stock_body = &stock_link["result"]["structuredContent"]["items"][0];
    for field in ["type", "path", "sha256", "bytes", "mimeType", "name"] {
        assert_eq!(native_body[field], stock_body[field]);
    }
    let mut request = frame(94, json!({}));
    request["method"] = json!("resources/read");
    request["params"]
        .as_object_mut()
        .unwrap()
        .retain(|key, _| key == "_meta");
    request["params"]["uri"] = json!(native_uri);
    let stock_read = rpc(request);
    assert_eq!(
        stock_read["result"]["contents"][0]["uri"], native_uri,
        "stock resource read did not accept the native issuer"
    );
    assert_eq!(
        stock_read["result"]["contents"][0]["blob"],
        redeemed["contents"][0]["blob"]
    );
}

// Keep this in the process-local owner fixture: another concurrent test must
// not observe ProcessHomeGuard's disposable profile.
fn configured_snapshot_omits_private_files() {
    use relai_mcp::installed_action_protocol::InstalledAction;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join("project");
    let state = temp.path().join("state");
    for directory in [&home, &root, &state] {
        fs::DirBuilder::new().mode(0o700).create(directory).unwrap();
    }
    let config = root.join("package.json");
    let audit = root.join("private-audit.txt");
    let doc = root.join("ordinary.txt");
    fs::write(&doc, "ordinary").unwrap();
    fs::write(&audit, "private audit sentinel").unwrap();
    let raw = json!({
        "version":7, "stateDir":state, "auditLogPath":audit,
        "scripts":{"private-sentinel":"not a project script"},
        "workspaces":{"fixture":{"path":root}}
    }).to_string();
    fs::write(&config, &raw).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(std::process::Command::new("git").args(["init","-q"]).current_dir(&root)
        .status().unwrap().success());
    let location = relai_config_domain::ConfigLocation::from_parts(
        home, temp.path().to_owned(), Some(config.clone().into_os_string()), None,
    ).unwrap();
    let prepare = |args: Value, connector| {
        open_live_profile(&location).unwrap().prepare_installed_snapshot(
            args.as_object().unwrap().clone(), OWNER, ["fixture".to_owned()].into(), connector,
        )
    };
    for injected in [
        json!({"snapshotBootstrap":true}), json!({"instructionPath":"ordinary.txt"}),
        json!({"journalLimit":500}), json!({"maxEntries":0}), json!({"maxEntries":20001}),
        json!({"snapshotProgress":"busy"}),
    ] {
        let mut args = json!({"workspace":"fixture"});
        args.as_object_mut().unwrap().extend(injected.as_object().unwrap().clone());
        assert!(prepare(args,true).is_err());
    }
    struct ContextFacts { started: bool }
    impl relai_mcp::installed_action_protocol::EffectChannel for ContextFacts {
        fn started(&mut self) -> Result<(), &'static str> {
            assert!(!self.started);
            self.started = true;
            Ok(())
        }
        fn work_context(&mut self, request: Value) -> Result<Value, &'static str> {
            assert!(self.started);
            assert_eq!(request["workId"], WORK);
            let mut facts = json!({"workId":WORK,"workspace":request["workspace"],"epoch":"0",
                "owner":OWNER,"intent":"auto","title":false,"objective":false,"activeRelatedWork":false});
            if request["workspace"] != "" && request["bootstrap"] != "none" {
                facts["supplemental"] = json!({"summary":false,"cached":false,"budget":4096,"terms":[],
                    "related":[],"cross":[],"conversation":[]});
            }
            Ok(facts)
        }
    }
    let context = |args: Value| open_live_profile(&location).unwrap().prepare_installed_context(
        args.as_object().unwrap().clone(), OWNER, ["fixture".to_owned()].into(), true,
    );
    for (alias, mode) in [("fixture","compact"), ("fixture","full"), ("fixture","none"), ("","full")] {
        let mut input = json!({"workspace":alias,"action":"context","work_id":WORK,"owner":OWNER,
            "epoch":"0","bootstrap":mode,"instructionPath":"ordinary.txt"});
        let InstalledAction::Ready(nested) = context(input.clone()).unwrap() else {
            panic!("Work.context already owns its Work state")
        };
        let mut source = ContextFacts {started:false};
        let body = (nested.execute)("208cb257-3619-40ef-8a33-506ffd421748", &mut source).unwrap();
        assert!(source.started);
        assert_eq!(body["work_id"], WORK);
        assert!(body["bootstrap"].get("root").is_none());
        if alias.is_empty() || mode == "none" { assert!(body.get("bootstrap").is_none()); }
        else {
            assert_eq!(body["bootstrap"]["mode"],mode);
            assert_eq!(body["bootstrap"].get("manifestContents").is_some(),mode=="full");
        }
        input["includeFiles"] = json!(true);
        assert!(context(input).is_err());
    }
    assert!(!state.join("durable-state.sqlite").exists());
    assert!(prepare(json!({"workspace":"fixture","paths":["ordinary.txt"]}), false).is_err());
    assert!(prepare(json!({"workspace":"fixture","root":root}), false).is_err());
    for connector in [false, true] {
        let InstalledAction::Ready(op) =
            prepare(json!({"workspace":"fixture","includeFiles":true}), connector).unwrap()
        else {
            panic!("independent Snapshot requires no history or settlement")
        };
        let mut calls = 0;
        let value = (op.execute)("208cb257-3619-40ef-8a33-506ffd421746", &mut || {
            calls += 1;
            Ok(())
        }).unwrap();
        assert_eq!(calls, 1);
        assert_eq!(value["workspace"], "fixture");
        assert_eq!(value["files"], json!(["ordinary.txt"]));
        assert_eq!(value["git"]["dirtyFiles"], 1);
        for omitted in ["private-audit.txt","private-sentinel","package.json"] {
            assert!(!value.to_string().contains(omitted), "exposed {omitted}");
        }
        if connector {
            for field in ["root","manifestContents","operationJournal","skipped"] {
                assert!(value.get(field).is_none(), "local field {field}");
            }
            assert_eq!(value["returnedFileCount"], 1);
        } else {
            assert_eq!(value["manifestContents"], json!({}));
            assert_eq!(value["root"], json!(root));
        }
    }
    assert_eq!(fs::read_to_string(&config).unwrap(), raw);
    assert_eq!(fs::read_to_string(&audit).unwrap(), "private audit sentinel");
    assert!(!state.join("durable-state.sqlite").exists());
}

#[test]
fn canonical_read_owns_configured_paths_and_scoped_spills_without_fallback() {
    configured_snapshot_omits_private_files();
    let owned = tempfile::tempdir().unwrap();
    let profile = owned.path().join("runtime");
    let home = owned.path().join("home");
    let repo = owned.path().join("repo");
    for directory in [&profile, &home, &repo] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .unwrap();
    }
    let secondary = owned.path().join("secondary");
    let other = owned.path().join("unassigned");
    fs::create_dir(&secondary).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(repo.join("note.txt"), "inert exact file\n").unwrap();
    fs::write(
        repo.join("other.txt"),
        "ordinary second file\r\nselected café 雪\r\nrest\r\n",
    )
    .unwrap();
    fs::write(other.join("other.txt"), "different, unassigned workspace").unwrap();
    fs::create_dir(repo.join("folder")).unwrap();
    fs::write(repo.join("folder/visible.txt"), "visible").unwrap();
    fs::write(repo.join("folder/ignored.txt"), "excluded by the fixture").unwrap();
    fs::write(repo.join("folder/ignored-config.txt"), "excluded by config").unwrap();
    fs::write(
        repo.join("folder/.relaiignore"),
        "ignored.txt\n.relaiignore\n",
    )
    .unwrap();
    fs::write(
        secondary.join("guide.txt"),
        "independently configured secondary file",
    )
    .unwrap();
    let signing_path = profile.join("request-state.key");
    fs::write(&signing_path, FIXTURE_KEY).unwrap();
    fs::set_permissions(signing_path, fs::Permissions::from_mode(0o600)).unwrap();
    put_spill(&profile, WORK, OUTPUT, &[b'a', 0xff, b'\n']);
    put_spill(
        &profile,
        &format!("workspace:fixture:principal:{OWNER}"),
        OUTPUT,
        b"independent output\n",
    );
    let open_profile = fs::File::open(&profile).unwrap();
    let state_file = profile.join("durable-state.sqlite");
    let config_path = owned.path().join("config.json");
    let owner_audit = repo.join("owner-audit.txt");
    fs::write(&owner_audit, "inert private audit fixture").unwrap();
    let mut wire = ReadConnection::new(None);
    let config = json!({"version":7,"stateDir":profile,"trustedBudgetMultiplier":3,
        "auditLogPath":owner_audit,
        "projectAccess":{"directFilesystem":true},"workspaces":{
        "fixture":{"path":repo, "sourcePaths":[repo, secondary], "context":{
            "excludePaths":["ignored-config.txt"]}},
        "unassigned":{"path":other},
    }});
    fs::write(&config_path, config.to_string()).unwrap();
    let location = relai_config_domain::ConfigLocation::from_parts(
        home.clone(),
        owned.path().to_owned(),
        Some(config_path.clone().into_os_string()),
        None,
    )
    .unwrap();
    let opened = open_live_profile(&location).unwrap();
    let direct_owner = open_live_profile(&location)
        .unwrap()
        .with_local_admin_read();
    let outside = owned.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(outside.join("listing")).unwrap();
    fs::write(outside.join("sample.txt"), "sample first\nsample second\n").unwrap();
    fs::write(
        outside.join("listing/visible.txt"),
        "ordinary directory entry\n",
    )
    .unwrap();
    fs::write(outside.join("listing/ignored.txt"), "excluded by fixture\n").unwrap();
    fs::write(
        outside.join("listing/.relaiignore"),
        "ignored.txt\n.relaiignore\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("sample.txt", outside.join("alias.txt")).unwrap();
    std::os::unix::fs::symlink(&config_path, outside.join("redirected.txt")).unwrap();
    let direct_paths = json!({"root":outside,"paths":["sample.txt"],"guidanceMode":"none"});
    assert_eq!(opened.config()["stateDir"], json!(profile));
    let scope = std::collections::BTreeSet::from(["fixture".to_owned()]);

    // Exercise the real configured and explicitly selected direct callers,
    // including the server-selected HOME and the verified extension tier. The
    // request supplies only a name; every catalog root comes from the held
    // profile/selected source or this process's authenticated HOME.
    let skill_header = |name: &str, description: &str| {
        format!("---\nname: {name}\ndescription: \"{description}\"\n---\n")
    };
    let write_local_skill = |root: &std::path::Path, folder: &str, body: &str| {
        let directory = root.join(".agents/skills").join(folder);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("SKILL.md"), body).unwrap();
    };
    write_local_skill(
        &repo,
        "v2-project",
        &(skill_header("v2-project", "Configured project skill")
            + "project-owned\n"),
    );
    write_local_skill(
        &home,
        "v2-extension",
        &(skill_header("v2-extension", "Lower-priority HOME duplicate")
            + "home duplicate\n"),
    );
    write_local_skill(
        &home,
        "v2-user",
        &(skill_header("v2-user", "Approved HOME skill") + "home-owned\n"),
    );
    let direct_skill_root = outside.join(".agents/skills/v2-direct");
    fs::create_dir_all(&direct_skill_root).unwrap();
    fs::write(
        direct_skill_root.join("SKILL.md"),
        skill_header("v2-direct", "Direct project skill") + "direct-owned\n",
    )
    .unwrap();

    let extension = profile.join("extensions/v2-extension");
    fs::create_dir_all(&extension).unwrap();
    let extension_skill = skill_header("v2-extension", "Verified extension skill")
        + "extension-owned\n";
    fs::write(extension.join("SKILL.md"), &extension_skill).unwrap();
    let extension_hash = format!("{:x}", Sha256::digest(extension_skill.as_bytes()));
    fs::write(
        extension.join("relai-extension.json"),
        format!(
            r#"{{"schemaVersion":1,"id":"v2-extension","name":"V2 extension","version":"1.0.0","description":"Verified extension skill","kind":"skill","compatibility":{{"relai":">=1.0.0 <2.0.0"}},"publisher":{{"name":"Rel.AI test"}},"repository":"https://example.invalid/v2-extension","permissions":["workspace.read"],"requires":{{"commands":[],"platforms":[]}},"entrypoints":{{"skill":"SKILL.md"}},"files":[{{"path":"SKILL.md","sha256":"{extension_hash}"}}]}}"#
        ),
    )
    .unwrap();
    let _home = ProcessHomeGuard::set(&home, &config_path);

    let project_skill = opened
        .call_read(
            &json!({"workspace":"fixture","skill":"v2-project","guidanceMode":"none"})
                .as_object()
                .unwrap()
                .clone(),
            OWNER,
            &scope,
            false,
        )
        .unwrap();
    assert_eq!(
        project_skill["structuredContent"]["items"][0]["source"],
        "project"
    );
    assert_eq!(
        project_skill["structuredContent"]["items"][0]["path"],
        ".agents/skills/v2-project/SKILL.md"
    );
    assert_eq!(
        project_skill["structuredContent"]["items"][0]["content"],
        "---\nname: v2-project\ndescription: \"Configured project skill\"\n---\nproject-owned\n"
    );

    let extension_skill = opened
        .call_read(
            &json!({"workspace":"fixture","skill":"v2-extension","guidanceMode":"none"})
                .as_object()
                .unwrap()
                .clone(),
            OWNER,
            &scope,
            false,
        )
        .unwrap();
    assert_eq!(
        extension_skill["structuredContent"]["items"][0]["source"],
        "extension"
    );
    assert_eq!(
        extension_skill["structuredContent"]["items"][0]["path"],
        "extension:v2-extension"
    );
    assert_eq!(
        extension_skill["structuredContent"]["items"][0]["content"],
        "---\nname: v2-extension\ndescription: \"Verified extension skill\"\n---\nextension-owned\n"
    );

    let home_skill = opened
        .call_read(
            &json!({"workspace":"fixture","skill":"v2-user","guidanceMode":"none"})
                .as_object()
                .unwrap()
                .clone(),
            OWNER,
            &scope,
            false,
        )
        .unwrap();
    assert_eq!(home_skill["structuredContent"]["items"][0]["source"], "user");
    assert_eq!(
        home_skill["structuredContent"]["items"][0]["path"],
        "user:v2-user"
    );
    assert_eq!(
        home_skill["structuredContent"]["items"][0]["content"],
        "---\nname: v2-user\ndescription: \"Approved HOME skill\"\n---\nhome-owned\n"
    );

    let direct_skill = direct_owner
        .call_read(
            &json!({"root":outside,"skill":"v2-direct","guidanceMode":"none"})
                .as_object()
                .unwrap()
                .clone(),
            OWNER,
            &scope,
            false,
        )
        .unwrap();
    assert_eq!(
        direct_skill["structuredContent"]["workspace"],
        "@filesystem"
    );
    assert_eq!(direct_skill["structuredContent"]["items"][0]["source"], "project");
    assert_eq!(
        direct_skill["structuredContent"]["items"][0]["path"],
        ".agents/skills/v2-direct/SKILL.md"
    );
    assert_eq!(
        direct_skill["structuredContent"]["items"][0]["content"],
        "---\nname: v2-direct\ndescription: \"Direct project skill\"\n---\ndirect-owned\n"
    );

    // The installed named effect uses its own stock 512 KiB raw default.
    // Its response still reaches the common public formatter: valid output
    // beyond the old 508 KiB private envelope is not an unavailable skill.
    {
        const RAW: usize = 512 * 1024;
        const CLIP: usize = 160 * 1024;
        let mut wide = skill_header("v2-wide", "Inert named size fixture").into_bytes();
        wide.resize(RAW, b'x');
        wide[CLIP - 1..CLIP + 3].copy_from_slice("🧭".as_bytes());
        let full_text = std::str::from_utf8(&wide).unwrap();
        write_local_skill(&repo, "v2-wide", full_text);
        let named = |args: Value| {
            opened.call_read(args.as_object().unwrap(), OWNER, &scope, false)
        };
        let full = named(json!({"workspace":"fixture","skill":"v2-wide"})).unwrap();
        let item = &full["structuredContent"]["items"][0];
        assert_eq!(item["source"], "project");
        assert_eq!(item["bytes"], RAW);
        assert_eq!(item["truncated"], false);
        assert_eq!(item["content"].as_str().unwrap(), full_text);
        assert!(serde_json::to_vec(&full).unwrap().len() > RAW);
        let clipped = named(json!({"workspace":"fixture","skill":"v2-wide","maxBytes":CLIP})).unwrap();
        let expected = String::from_utf8_lossy(&wide[..CLIP]);
        let item = &clipped["structuredContent"]["items"][0];
        assert_eq!(item["bytes"], RAW);
        assert_eq!(item["truncated"], true);
        assert_eq!(item["content"].as_str().unwrap(), expected.as_ref());
        assert!(expected.ends_with('�'));
        assert_eq!(expected.len(), CLIP + 2);

        let direct_catalog = outside.join(".agents/skills/v2-wide");
        fs::create_dir_all(&direct_catalog).unwrap();
        fs::rename(repo.join(".agents/skills/v2-wide/SKILL.md"), direct_catalog.join("SKILL.md")).unwrap();
        let direct = direct_owner.call_read(
            json!({"root":outside,"skill":"v2-wide"}).as_object().unwrap(), OWNER, &scope, false,
        ).unwrap();
        assert_eq!(direct["structuredContent"]["workspace"], "@filesystem");
        assert_eq!(direct["structuredContent"]["items"][0]["content"].as_str().unwrap(), full_text);

        // Exercise the same verified extension (which has a HOME duplicate)
        // at the exact bound and split, then with one extra hash-verified byte.
        let manifest_path = extension.join("relai-extension.json");
        let original_manifest = fs::read(&manifest_path).unwrap();
        let extension_path = extension.join("SKILL.md");
        let original_extension = fs::read(&extension_path).unwrap();
        let verify_bytes = |bytes: &[u8]| {
            let mut manifest: Value = serde_json::from_slice(&original_manifest).unwrap();
            manifest["files"][0]["sha256"] = json!(format!("{:x}", Sha256::digest(bytes)));
            fs::write(&extension_path, bytes).unwrap();
            fs::write(&manifest_path, manifest.to_string()).unwrap();
        };
        verify_bytes(&wide);
        let ext = named(json!({"workspace":"fixture","skill":"v2-extension"})).unwrap();
        assert_eq!(ext["structuredContent"]["items"][0]["source"], "extension");
        assert_eq!(ext["structuredContent"]["items"][0]["bytes"], RAW);
        assert_eq!(ext["structuredContent"]["items"][0]["content"].as_str().unwrap(), full_text);
        let ext = named(json!({"workspace":"fixture","skill":"v2-extension","maxBytes":CLIP})).unwrap();
        assert_eq!(ext["structuredContent"]["items"][0]["content"].as_str().unwrap(), expected.as_ref());
        assert_eq!(ext["structuredContent"]["items"][0]["truncated"], true);
        wide.push(b'x');
        verify_bytes(&wide);
        assert!(named(json!({"workspace":"fixture","skill":"v2-extension"})).is_err());
        fs::write(&extension_path, original_extension).unwrap();
        fs::write(&manifest_path, original_manifest).unwrap();
    }

    let outside_read =
        |args: &Value| direct_owner.call_read(args.as_object().unwrap(), OWNER, &scope, false);
    assert_eq!(
        opened
            .call_read(direct_paths.as_object().unwrap(), OWNER, &scope, false)
            .unwrap_err(),
        "AUTHORIZATION_DENIED",
    );
    let direct_result = outside_read(&direct_paths).unwrap();
    assert_eq!(
        direct_result["structuredContent"]["workspace"],
        "@filesystem"
    );
    assert_eq!(
        direct_result["structuredContent"]["items"][0]["path"],
        "sample.txt"
    );
    assert_eq!(
        direct_result["structuredContent"]["items"][0]["content"],
        "sample first\nsample second\n"
    );
    let inferred = json!({"ranges":[{"path":outside.join("sample.txt"),"startLine":2,"endLine":2}],
        "guidanceMode":"none"});
    assert_eq!(
        outside_read(&inferred).unwrap()["structuredContent"]["items"][0]["content"],
        "sample second\n"
    );
    let directory = json!({"root":outside,"paths":["listing","alias.txt"],"guidanceMode":"none"});
    let tree = outside_read(&directory).unwrap();
    assert_eq!(
        tree["structuredContent"]["items"][0]["files"],
        json!(["listing/visible.txt"])
    );
    assert_eq!(
        tree["structuredContent"]["items"][1]["content"],
        "sample first\nsample second\n"
    );
    let redirected = json!({"root":outside,"paths":["redirected.txt"],"guidanceMode":"none"});
    assert_eq!(
        outside_read(&redirected).unwrap()["structuredContent"]["returnedCount"],
        0
    );
    let private = json!({"root":owned.path(),"paths":["config.json"],"guidanceMode":"none"});
    assert_eq!(
        outside_read(&private).unwrap()["structuredContent"]["returnedCount"],
        0
    );
    let mut unsupported = direct_paths.clone();
    unsupported["asResource"] = json!(true);
    assert_eq!(
        outside_read(&unsupported).unwrap_err(),
        "DIRECT_FILESYSTEM_RESOURCE_UNSUPPORTED"
    );
    let mut conflict = direct_paths.clone();
    conflict["workspace"] = json!("fixture");
    assert_eq!(
        outside_read(&conflict).unwrap_err(),
        "DIRECT_FILESYSTEM_SCOPE_CONFLICT"
    );
    assert_eq!(
        outside_read(&json!({"paths":["sample.txt"],"guidanceMode":"none"})).unwrap_err(),
        "DIRECT_FILESYSTEM_ROOT_REQUIRED",
    );
    let ordinary_before_history =
        json!({"workspace":"fixture","paths":["note.txt"],"guidanceMode":"none"});
    assert_eq!(
        opened
            .call_read(
                ordinary_before_history.as_object().unwrap(),
                OWNER,
                &scope,
                false
            )
            .unwrap()["structuredContent"]["items"][0]["content"],
        "inert exact file\n"
    );
    assert!(
        !state_file.exists(),
        "independent Read must not create a history store"
    );
    let cold = opened
        .prepare_read(
            ordinary_before_history.as_object().unwrap(),
            OWNER,
            &scope,
            false,
        )
        .unwrap();
    let ReadPreparation::Ready(cold) = cold else {
        panic!("independent Read isn't a Work write")
    };
    assert_eq!(cold.workspace(), "fixture");
    assert_eq!(cold.work_id(), None);
    assert_eq!(cold.clear_revision(), None);
    assert!(!cold.is_terminal_reference());
    let mut entered = 0;
    let sampled = opened
        .execute_installed_prepared_read(cold, &scope, "", &mut || {
            entered += 1;
            // The authorized file is still the same file. A read which had
            // already consumed its bytes before Go would return the old body.
            fs::write(repo.join("note.txt"), "sampled after Go\n").unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(entered, 1);
    assert_eq!(
        sampled["structuredContent"]["items"][0]["content"],
        "sampled after Go\n"
    );
    fs::write(repo.join("note.txt"), "inert exact file\n").unwrap();
    assert!(!state_file.exists());
    // Explicit configured file links use the same held source, including
    // absolute targets proven within that source. Directory walks remain
    // no-follow; a named file or directory may resolve its own held alias.
    {
        use std::os::unix::fs::symlink;

        let relative = repo.join("relative-link.txt");
        let absolute = repo.join("absolute-link.txt");
        let docs = secondary.join("guide-absolute.txt");
        symlink("note.txt", &relative).unwrap();
        symlink(repo.join("note.txt"), &absolute).unwrap();
        symlink("guide.txt", secondary.join("guide-relative.txt")).unwrap();
        symlink(secondary.join("guide.txt"), &docs).unwrap();
        symlink("folder", repo.join("linked-dir")).unwrap();
        symlink(repo.join("folder"), repo.join("absolute-dir")).unwrap();
        symlink("visible.txt", repo.join("folder/nested-link.txt")).unwrap();
        // Keep the secondary source's existing root-listing expectation:
        // generated directories are skipped in discovery but explicit Read
        // still applies the selected directory's own policy.
        fs::create_dir(secondary.join("build")).unwrap();
        for leaf in ["visible.txt", "ignored.txt", "ignored-config.txt", ".relaiignore"] {
            fs::copy(repo.join("folder").join(leaf), secondary.join("build").join(leaf)).unwrap();
        }
        symlink("visible.txt", secondary.join("build/nested-link.txt")).unwrap();
        symlink("build", secondary.join("linked-dir")).unwrap();
        symlink(secondary.join("build"), secondary.join("absolute-dir")).unwrap();
        symlink("folder/..", repo.join("parent-target-dir")).unwrap();
        symlink(&repo, repo.join("root-target-dir")).unwrap();
        symlink(secondary.join("build"), repo.join("cross-source-dir")).unwrap();
        symlink(outside.join("listing"), repo.join("outside-dir")).unwrap();

        let labels = json!({"workspace":"fixture","guidanceMode":"none","paths":[
            "relative-link.txt","absolute-link.txt","source:2/guide-relative.txt",
            "source:2/guide-absolute.txt","linked-dir/visible.txt"
        ]});
        let read = |args: &Value| {
            opened
                .call_read(args.as_object().unwrap(), OWNER, &scope, false)
                .unwrap()
        };
        let all = read(&labels);
        let all = all["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(all.len(), 5);
        for (index, row) in all.iter().enumerate() {
            assert_eq!(row["path"], labels["paths"][index]);
            let expected = match index {
                0 | 1 => "inert exact file\n",
                2 | 3 => "independently configured secondary file",
                _ => "visible",
            };
            assert_eq!(row["content"], expected);
        }

        let directory_labels = ["linked-dir", "absolute-dir", "source:2/linked-dir", "source:2/absolute-dir"];
        let listed = read(&json!({"workspace":"fixture","paths":directory_labels,"maxEntries":10}));
        let listed = listed["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(listed.len(), directory_labels.len());
        for (item, label) in listed.iter().zip(directory_labels) {
            assert_eq!(item["type"], "directory");
            assert_eq!(item["path"], label);
            assert_eq!(item["files"], json!([format!("{label}/visible.txt")]));
            assert_eq!(item["fileCount"], 1);
            assert_eq!(item["truncated"], false);
            let skipped = item["skipped"].as_array().unwrap();
            for basename in [".relaiignore", "ignored.txt", "ignored-config.txt"] {
                assert!(skipped.contains(&json!({"path":format!("{label}/{basename}"),"reason":"excluded by context policy"})));
            }
            assert!(skipped.contains(&json!({"path":format!("{label}/nested-link.txt"),"reason":"symlink skipped"})));
        }
        let limited = read(&json!({"workspace":"fixture","paths":["source:2/linked-dir"],"maxEntries":1}));
        assert_eq!(limited["structuredContent"]["truncated"], true);
        assert_eq!(limited["structuredContent"]["items"][0]["truncated"], true);
        let root_aliases = read(&json!({"workspace":"fixture","paths":["root-target-dir","parent-target-dir"],"maxEntries":1}));
        assert_eq!(root_aliases["structuredContent"]["returnedCount"], 2);
        assert_eq!(root_aliases["structuredContent"]["items"][0]["path"], "root-target-dir");
        assert_eq!(root_aliases["structuredContent"]["items"][1]["path"], "parent-target-dir");
        assert!(opened.call_read(
            json!({"workspace":"fixture","paths":["linked-dir"],"asResource":true}).as_object().unwrap(),
            OWNER, &scope, false,
        ).is_err());

        // Crossing to a different configured source is still not this
        // grant. These fixtures are all inert and under the test directory.
        symlink(secondary.join("guide.txt"), repo.join("cross-source.txt")).unwrap();
        symlink(outside.join("sample.txt"), repo.join("outside-link.txt")).unwrap();
        symlink("../outside/sample.txt", repo.join("up-link.txt")).unwrap();
        symlink(&owner_audit, repo.join("audit-link.txt")).unwrap();
        symlink(&config_path, repo.join("config-link.txt")).unwrap();
        fs::create_dir(repo.join(".rel-ai-mcp")).unwrap();
        fs::write(
            repo.join(".rel-ai-mcp/example.txt"),
            "inert private name fixture",
        )
        .unwrap();
        symlink(".rel-ai-mcp/example.txt", repo.join("home-link.txt")).unwrap();
        symlink(".rel-ai-mcp", repo.join("private-dir")).unwrap();
        symlink("note.txt/", repo.join("dir-required.txt")).unwrap();
        symlink("alias-loop.txt", repo.join("alias-loop.txt")).unwrap();
        let denied = read(
            &json!({"workspace":"fixture","guidanceMode":"none","paths":[
                "cross-source.txt","outside-link.txt","audit-link.txt","config-link.txt","home-link.txt",
                "dir-required.txt","alias-loop.txt","up-link.txt",
                "cross-source-dir","outside-dir","private-dir"
            ]}),
        );
        assert_eq!(denied["structuredContent"]["returnedCount"], 0);
        assert_eq!(
            denied["structuredContent"]["skipped"]
                .as_array()
                .unwrap()
                .len(),
            11
        );

        // The selected config may itself be located inside a project root.
        // It is still private to the installed owner, even under a safe label.
        let in_root_config = repo.join("owner-config.json");
        fs::write(&in_root_config, config.to_string()).unwrap();
        symlink("owner-config.json", repo.join("in-root-config-link.txt")).unwrap();
        let alternate_location = relai_config_domain::ConfigLocation::from_parts(
            owned.path().join("home"),
            owned.path().to_owned(),
            Some(in_root_config.into_os_string()),
            None,
        )
        .unwrap();
        let alternate_profile = open_live_profile(&alternate_location).unwrap();
        let private = alternate_profile
            .call_read(
                json!({"workspace":"fixture","paths":["in-root-config-link.txt"]})
                    .as_object()
                    .unwrap(),
                OWNER,
                &scope,
                false,
            )
            .unwrap();
        assert_eq!(private["structuredContent"]["returnedCount"], 0);
        let nested_config = repo.join("folder/owner-config.json");
        fs::write(&nested_config, config.to_string()).unwrap();
        let nested_location = relai_config_domain::ConfigLocation::from_parts(
            owned.path().join("home"), owned.path().to_owned(),
            Some(nested_config.clone().into_os_string()), None,
        ).unwrap();
        let alias_with_private_descendant = open_live_profile(&nested_location).unwrap().call_read(
            json!({"workspace":"fixture","paths":["linked-dir"]}).as_object().unwrap(),
            OWNER, &scope, false,
        ).unwrap();
        let private_listing = &alias_with_private_descendant["structuredContent"]["items"][0];
        assert_eq!(private_listing["files"], json!(["linked-dir/visible.txt"]));
        assert!(!private_listing.to_string().contains("owner-config.json"));
        fs::remove_file(&nested_config).unwrap();
        let list = read(&json!({"workspace":"fixture","paths":["."],"maxEntries":500}));
        let list = &list["structuredContent"]["items"][0];
        assert!(
            list["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| !entry.as_str().unwrap().contains("linked-dir"))
        );
        assert!(
            !list["files"]
                .as_array()
                .unwrap()
                .contains(&json!("absolute-link.txt"))
        );

        let issue = |label| read(&json!({"workspace":"fixture","paths":[label],"asResource":true}));
        let link = issue("absolute-link.txt");
        assert_eq!(
            link["structuredContent"]["items"][0]["path"],
            "absolute-link.txt"
        );
        let uri = link["structuredContent"]["resourceLink"]["uri"]
            .as_str()
            .unwrap();
        let second = issue("source:2/guide-absolute.txt");
        assert_eq!(
            second["structuredContent"]["items"][0]["path"],
            "source:2/guide-absolute.txt"
        );
        let second_uri = second["structuredContent"]["resourceLink"]["uri"]
            .as_str()
            .unwrap();
        assert_eq!(
            opened.read_resource(second_uri, OWNER, &scope).unwrap()["contents"][0]["blob"],
            "aW5kZXBlbmRlbnRseSBjb25maWd1cmVkIHNlY29uZGFyeSBmaWxl"
        );
        assert!(opened.read_resource(uri, PEER, &scope).is_err());
        assert!(
            opened
                .call_read(
                    json!({"workspace":"fixture","paths":["audit-link.txt"],"asResource":true})
                        .as_object()
                        .unwrap(),
                    OWNER,
                    &scope,
                    false,
                )
                .is_err()
        );

        // The stock token binds the display path and bytes, not an inode
        // from a previous authorized call. Each redemption pins anew.
        let alternate = repo.join("alternate.txt");
        fs::write(&alternate, "inert exact file\n").unwrap();
        fs::remove_file(&absolute).unwrap();
        symlink(&alternate, &absolute).unwrap();
        assert_eq!(
            opened.read_resource(uri, OWNER, &scope).unwrap()["contents"][0]["blob"],
            "aW5lcnQgZXhhY3QgZmlsZQo="
        );
        fs::write(&alternate, "inert exact File\n").unwrap();
        assert_eq!(
            opened.read_resource(uri, OWNER, &scope).unwrap_err(),
            relai_read_action::ARTIFACT_STALE,
        );
        fs::remove_file(&absolute).unwrap();
        symlink("folder", &absolute).unwrap();
        assert!(opened.read_resource(uri, OWNER, &scope).is_err());
        fs::remove_file(&absolute).unwrap();
        symlink(&owner_audit, &absolute).unwrap();
        assert!(opened.read_resource(uri, OWNER, &scope).is_err());

        let waiting = opened
            .prepare_read(
                json!({"workspace":"fixture","paths":["relative-link.txt"]})
                    .as_object()
                    .unwrap(),
                OWNER,
                &scope,
                false,
            )
            .unwrap();
        let ReadPreparation::Ready(effect) = waiting else {
            panic!("explicit configured file observation is read-only");
        };
        let denied = opened
            .execute_prepared_read(effect, &scope, &mut || {
                fs::remove_file(&relative).unwrap();
                symlink(&owner_audit, &relative).unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(denied["structuredContent"]["returnedCount"], 0);
    }
    // Exercise the actual configured caller and its one-use Ready effect,
    // not just the raw selection domain. Two ordered windows share a digest
    // and a descriptor observation even though the file exceeds 16 MiB.
    {
        use std::io::{Seek, SeekFrom, Write};
        let first_line = b"first row\r\n";
        let block = vec![b'x'; 1024 * 1024];
        let large = repo.join("large-text.js");
        let mut file = fs::File::create(&large).unwrap();
        file.write_all(first_line).unwrap();
        for _ in 0..17 {
            file.write_all(&block).unwrap();
        }
        let file_bytes = first_line.len() + 17 * block.len();
        file.seek(SeekFrom::Start(65_534)).unwrap();
        file.write_all("🐝".as_bytes()).unwrap();
        file.seek(SeekFrom::Start(131_071)).unwrap();
        file.write_all(b"${").unwrap(); // One interpolation marker straddles a raw chunk.
        file.seek(SeekFrom::Start(file_bytes as u64 - 3)).unwrap();
        file.write_all(&[0xff, 0xf0, 0x9f]).unwrap(); // Two lossy replacements.
        drop(file);
        let args = json!({"workspace":"fixture","guidanceMode":"compact","maxBytes":1000,
            "ranges":[{"path":"large-text.js","startLine":2,"endLine":2},
                      {"path":"large-text.js","startLine":1,"endLine":1}]});
        let started = opened
            .prepare_read(args.as_object().unwrap(), OWNER, &scope, true)
            .unwrap();
        let ReadPreparation::Ready(effect) = started else {
            panic!("large Read is not a Work mutation")
        };
        let receipt = opened
            .execute_prepared_read(effect, &scope, &mut || Ok(()))
            .unwrap();
        let rows = receipt["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["content"], "x".repeat(1000));
        assert_eq!(rows[1]["content"], "first row\r\n");
        assert_eq!(rows[0]["truncated"], true);
        assert_eq!(rows[1]["truncated"], false);
        let exact_sha = format!("{:x}", Sha256::digest(fs::read(large).unwrap()));
        for row in rows {
            assert_eq!(row["bytes"], file_bytes);
            assert_eq!(row["sha256"], exact_sha);
            assert_eq!(row["lineCount"], 2);
            assert!(
                row.get("writeHint").is_none(),
                "stock compact advice uses the selected window"
            );
        }

        let mut full = args.clone();
        full["guidanceMode"] = json!("full");
        let started = opened
            .prepare_read(full.as_object().unwrap(), OWNER, &scope, true)
            .unwrap();
        let ReadPreparation::Ready(effect) = started else {
            panic!("full Read is not a Work mutation")
        };
        let full = opened
            .execute_prepared_read(effect, &scope, &mut || Ok(()))
            .unwrap();
        let full_rows = full["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(full_rows.len(), rows.len());
        for (full_row, clipped_row) in full_rows.iter().zip(rows) {
            for field in [
                "lineCount", "lineRange", "content", "sha256", "bytes", "truncated",
            ] {
                assert_eq!(full_row[field], clipped_row[field], "{field}");
            }
            assert_eq!(
                full_row["writeGuidance"]["fileShape"],
                json!({"bytes":file_bytes + 3,"lineCount":2,
                    "extension":".js","interpolationMarkers":1})
            );
            assert_eq!(
                full_row["writeGuidance"]["recommendedMode"],
                "exact-replace"
            );
        }
        assert!(full_rows[0]["hint"].is_string());
        assert!(full_rows[1].get("hint").is_none());

        // Initially only 8,000 bytes are considered for the binary sniff.
        // A sparse suffix exercises the previous 128 MiB cutoff without
        // consuming 128 MiB of disk or returning any of its hole bytes.
        let large_sparse = repo.join("long-scan.txt");
        let mut file = fs::File::create(large_sparse).unwrap();
        file.write_all(first_line).unwrap();
        file.write_all(&block[..8000]).unwrap();
        let scan_bytes = 128 * 1024 * 1024 + 1;
        file.set_len(scan_bytes).unwrap();
        drop(file);
        let larger = json!({"workspace":"fixture","paths":["long-scan.txt"],"endLine":1,
            "guidanceMode":"none","maxBytes":1000});
        let larger = opened
            .call_read(larger.as_object().unwrap(), OWNER, &scope, false)
            .unwrap();
        let larger = &larger["structuredContent"]["items"][0];
        assert_eq!(larger["bytes"], scan_bytes);
        assert_eq!(larger["lineCount"], 2);
        assert_eq!(
            larger["sha256"],
            "b2630e58a63a24ec68a5dfa639bee26f8df246915800f4eda4a6d62e7db73f29"
        );
        assert_eq!(larger["content"], "first row\r\n");
        assert_eq!(larger["truncated"], false);

        let mut raw = Vec::from([0xffu8; 400]);
        raw.extend_from_slice(&[b'A'; 650]);
        raw.push(b'\n');
        raw.extend_from_slice(&block[..512 * 1024]);
        fs::write(outside.join("raw-clipping.txt"), &raw).unwrap();
        let args = json!({"root":outside,"guidanceMode":"none","maxBytes":1000,
            "ranges":[{"path":"raw-clipping.txt","startLine":1,"endLine":1}]});
        let actual = outside_read(&args).unwrap();
        let selected = &actual["structuredContent"]["items"][0];
        assert_eq!(actual["structuredContent"]["workspace"], "@filesystem");
        assert_eq!(selected["returnedBytes"], 1800);
        assert_eq!(
            selected["content"],
            format!("{}{}", "\u{fffd}".repeat(400), "A".repeat(600))
        );
        assert_eq!(selected["sha256"], format!("{:x}", Sha256::digest(&raw)));
        assert_eq!(
            selected["lineRange"],
            json!({"startLine":1,"endLine":1,"totalLines":2})
        );
        assert_eq!(selected["truncated"], true);

        let mut full = args.clone();
        full["guidanceMode"] = json!("full");
        let full = outside_read(&full).unwrap();
        let selected = &full["structuredContent"]["items"][0];
        assert_eq!(selected["truncated"], true);
        assert_eq!(selected["content"], "");
        assert_eq!(selected["returnedBytes"], 0);
        assert_eq!(
            selected["writeGuidance"]["fileShape"]["bytes"],
            raw.len() + 800
        );
    }
    assert!(!state_file.exists());
    let mut db = Connection::open(&state_file).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;
        INSERT INTO state_meta VALUES ('schema_version','2'),('extension_schema_version','6'),
            ('task_history_read_settlement_v1','1'),('task_history_clear_revision_v1','0');
        CREATE TABLE task_history(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,payload TEXT NOT NULL) STRICT;
        CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,status TEXT NOT NULL,workspace TEXT NOT NULL,payload TEXT NOT NULL) STRICT;
        CREATE TABLE session_policies(workspace TEXT NOT NULL,task_id TEXT NOT NULL,updated_at_ms INTEGER NOT NULL,
            payload TEXT NOT NULL,PRIMARY KEY(workspace,task_id)) STRICT;
        INSERT INTO state_meta VALUES ('session_policies_legacy_migrated_v1','1');
        CREATE TRIGGER invalidate_update AFTER UPDATE ON task_history BEGIN
            UPDATE state_meta SET value='invalidated' WHERE key='task_history_read_authority_v1:'||NEW.id;
        END;").unwrap();
    let mut get = |db: &mut Connection, owner: &str, id: u64, args: Value| {
        let mut live = LiveRead {
            profile: &open_profile,
            direct_private_paths: None,
            work_db: Some(db),
            principal_fingerprint: owner,
            repository_read_aliases: &scope,
            connector: false,
        };
        wire.dispatch_live_read(&frame(id, args), &config, &mut live, |_| {
            panic!("live Read cannot fall back")
        })
        .unwrap()
    };
    publish(&mut db, 1, "running");

    // An installed parent acquires this exact request claim only after its
    // Work settlement has committed. The read-only Rust connection observes
    // it around Go and leaves release to the parent after child completion.
    {
        const REQUEST_ID: &str = "208cb257-3619-40ef-8a33-506ffd421746";
        db.execute_batch(
            "CREATE TABLE work_read_handoff_leases_v1(
                work_id TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE) STRICT;",
        )
        .unwrap();
        db.execute(
            "INSERT INTO work_read_handoff_leases_v1(work_id,token) VALUES(?1,?2)",
            [WORK, REQUEST_ID],
        )
        .unwrap();
        let snapshot = || {
            use relai_mcp::installed_action_protocol::InstalledAction;
            let InstalledAction::Ready(op) = open_live_profile(&location).unwrap()
                .prepare_installed_snapshot(
                    json!({"work_id":WORK,"includeFiles":true}).as_object().unwrap().clone(),
                    OWNER, scope.clone(), false,
                ).unwrap() else { panic!("bound Snapshot unexpectedly needs settlement") };
            op
        };
        assert_eq!((snapshot().execute)("208cb257-3619-40ef-8a33-506ffd421740", &mut || {
            panic!("Snapshot must have the authenticated request's claim before starting")
        }), Err("NATIVE_WORK_HANDOFF_UNAVAILABLE"));
        let snapshot_result = (snapshot().execute)(REQUEST_ID, &mut || Ok(())).unwrap();
        assert_eq!(snapshot_result["workspace"], "fixture");
        assert!(snapshot_result["files"].as_array().unwrap().contains(&json!("note.txt")));
        assert!(!snapshot_result.to_string().contains("owner-audit.txt"));
        let args = json!({"work_id":WORK,"paths":["note.txt"],"guidanceMode":"none"});
        let ReadPreparation::Ready(effect) = opened
            .prepare_read(args.as_object().unwrap(), OWNER, &scope, false)
            .unwrap()
        else {
            panic!("the parent's settled Work must be ready")
        };
        let mut started = 0;
        let result = opened
            .execute_installed_prepared_read(effect, &scope, REQUEST_ID, &mut || {
                started += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(started, 1);
        assert_eq!(
            result["structuredContent"]["items"][0]["content"],
            "inert exact file\n"
        );
        let retained: String = db
            .query_row(
                "SELECT token FROM work_read_handoff_leases_v1 WHERE work_id=?1",
                [WORK],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            retained, REQUEST_ID,
            "Rust must never release the parent's claim"
        );
        assert_eq!((snapshot().execute)(REQUEST_ID, &mut || {
            db.execute("DELETE FROM work_read_handoff_leases_v1 WHERE work_id=?1", [WORK]).unwrap();
            Ok(())
        }), Err("NATIVE_WORK_HANDOFF_UNAVAILABLE"), "never disclose after claim revocation");
        assert_eq!((snapshot().execute)(REQUEST_ID, &mut || {
            panic!("expired claim must not reach Snapshot")
        }), Err("NATIVE_WORK_HANDOFF_UNAVAILABLE"));
        db.execute("INSERT INTO work_read_handoff_leases_v1 VALUES(?1,?2)", [WORK, REQUEST_ID]).unwrap();
        assert_eq!(
            db.execute(
                "DELETE FROM work_read_handoff_leases_v1 WHERE work_id=?1 AND token=?2",
                [WORK, REQUEST_ID],
            )
            .unwrap(),
            1
        );
    }

    // The ordinary effect may use a current stock session only when it is
    // the same sealed configured Work and alias. Preserve explicit limits,
    // the connector total budget, and the cold independent Read path.
    {
        use relai_config_domain::{epoch_millis, iso_from_epoch_millis};

        fs::write(repo.join("session-budget.txt"), vec![b'x'; 3 * 1024 * 1024 + 5]).unwrap();
        let text = json!({"work_id":WORK,"paths":["session-budget.txt"],"guidanceMode":"none"});
        let read = |args: &Value, connector: bool| {
            opened
                .call_read(args.as_object().unwrap(), OWNER, &scope, connector)
                .unwrap()
        };
        let now = epoch_millis().unwrap();
        let policy_at = |stamp: u64, payload_stamp: u64| {
            let timestamp = iso_from_epoch_millis(payload_stamp).unwrap();
            let policy = json!({"workspace":"fixture","taskId":WORK,"updatedAt":timestamp,
                "createdAt":timestamp,"baselineCaptured":true,"baselineDirty":[]});
            db.execute(
                "INSERT INTO session_policies VALUES('fixture',?1,?2,?3)
                 ON CONFLICT(workspace,task_id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload",
                (WORK, stamp, policy.to_string()),
            )
            .unwrap();
        };
        let item = &read(&text, false)["structuredContent"]["items"][0];
        assert_eq!(item["returnedBytes"], 1024 * 1024);
        policy_at(now - 1, now - 1);
        let result = read(&text, false);
        let item = &result["structuredContent"]["items"][0];
        assert_eq!(item["returnedBytes"], 3 * 1024 * 1024);
        assert_eq!(item["truncated"], true);
        assert!(item.get("cacheHit").is_none());
        assert_eq!(read(&text, true)["structuredContent"]["items"][0]["returnedBytes"], 384 * 1024);

        let mut limited = text.clone();
        limited["maxBytes"] = json!(1000);
        assert_eq!(read(&limited,false)["structuredContent"]["items"][0]["returnedBytes"], 1000);
        let many = json!({"work_id":WORK,"guidanceMode":"none","ranges":[
            {"path":"session-budget.txt","startLine":1},
            {"path":"session-budget.txt","startLine":1},
            {"path":"session-budget.txt","startLine":1}
        ]});
        let many = read(&many, true);
        let items = many["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        for item in items {
            assert_eq!(item["returnedBytes"], 1024 * 1024 / 3);
        }
        let independent = json!({"workspace":"fixture","independent":true,
            "paths":["session-budget.txt"],"guidanceMode":"none"});
        assert_eq!(
            read(&independent,true)["structuredContent"]["items"][0]["returnedBytes"],
            128 * 1024,
            "do not infer someone else's sole active session"
        );
        assert_eq!(
            opened.call_read(text.as_object().unwrap(), PEER, &scope, true).unwrap_err(),
            "TASK_NOT_FOUND"
        );

        let start = opened.prepare_read(text.as_object().unwrap(), OWNER, &scope, true).unwrap();
        let ReadPreparation::Ready(effect) = start else {
            panic!("session budget never changes Work");
        };
        assert_eq!(
            opened.execute_prepared_read(effect, &scope, &mut || {
                db.execute("DELETE FROM session_policies WHERE workspace='fixture' AND task_id=?1", [WORK])
                    .unwrap();
                Ok(())
            }).unwrap_err(),
            "TASK_HISTORY_UNAVAILABLE",
            "the selected bytes cannot survive its expired larger budget"
        );
        policy_at(now - 8 * 60 * 60 * 1000 - 1, now - 8 * 60 * 60 * 1000 - 1);
        assert_eq!(read(&text,true)["structuredContent"]["items"][0]["returnedBytes"], 128 * 1024);
        policy_at(now - 1, now - 2);
        assert_eq!(read(&text,true)["structuredContent"]["items"][0]["returnedBytes"], 128 * 1024);
        db.execute("DELETE FROM session_policies WHERE workspace='fixture' AND task_id=?1", [WORK])
            .unwrap();
    }

    let mut direct_work = direct_paths.clone();
    direct_work["work_id"] = json!(WORK);
    assert_eq!(
        outside_read(&direct_work).unwrap_err(),
        "DIRECT_FILESYSTEM_SCOPE_CONFLICT"
    );
    let files =
        json!({"workspace":"fixture","work_id":WORK,"paths":["note.txt"],"guidanceMode":"none"});
    let from_live_wal = opened
        .call_read(files.as_object().unwrap(), OWNER, &scope, false)
        .unwrap();
    assert_eq!(
        from_live_wal["structuredContent"]["items"][0]["content"],
        "inert exact file\n"
    );
    let ordinary = get(&mut db, OWNER, 1, files.clone());
    assert_eq!(
        ordinary["result"]["structuredContent"]["items"][0]["content"],
        "inert exact file\n"
    );
    let ungranted = get(
        &mut db,
        OWNER,
        2,
        json!({"workspace":"unassigned","paths":["other.txt"]}),
    );
    assert_eq!(ungranted["error"]["message"], "AUTHORIZATION_DENIED");
    let mixed_args = json!({
        "workspace":"fixture", "paths":["./other.txt", "folder", "source:2/guide.txt",
            "source:2", "note.txt"],
        "ranges":[{"path":"other.txt","startLine":2,"endLine":2}],
        "maxEntries":20, "maxBytes":2048, "guidanceMode":"none"
    });
    let mixed = get(&mut db, OWNER, 8, mixed_args.clone());
    let body = &mixed["result"]["structuredContent"];
    assert_eq!(body["returnedCount"], 5, "{mixed}");
    assert_eq!(body["items"][0]["content"], "selected café 雪\r\n");
    assert_eq!(body["items"][1]["files"], json!(["folder/visible.txt"]));
    assert_eq!(body["items"][2]["path"], "source:2/guide.txt");
    assert_eq!(body["items"][3]["files"], json!(["source:2/guide.txt"]));
    assert_eq!(body["items"][4]["content"], "inert exact file\n");
    compare_stock(
        owned.path(),
        &config,
        &mixed_args,
        body,
        &direct_owner,
        &scope,
    );
    let missing = get(
        &mut db,
        OWNER,
        701,
        json!({
            "workspace":"fixture", "paths":["note.txt", "absent.txt"],
            "guidanceMode":"none"
        }),
    );
    let missing = &missing["result"]["structuredContent"];
    assert_eq!(missing["returnedCount"], 1);
    assert_eq!(missing["items"][0]["content"], "inert exact file\n");
    assert_eq!(
        missing["skipped"],
        json!([{"path":"absent.txt","reason":"File not found."}])
    );
    // Unknown selectors keep the requested public label but format the
    // validated source number, matching both installed transport modes.
    for connector in [false, true] {
        let unknown = opened
            .call_read(
                json!({"workspace":"fixture","guidanceMode":"none",
                    "paths":["source:3/twin.txt","source:012/twin.txt"]})
                .as_object()
                .unwrap(),
                OWNER,
                &scope,
                connector,
            )
            .unwrap();
        assert_eq!(unknown["isError"], true);
        let unknown = &unknown["structuredContent"];
        assert_eq!(unknown["items"], json!([]));
        assert_eq!(unknown["requestedCount"], 2);
        assert_eq!(unknown["returnedCount"], 0);
        assert_eq!(unknown["skipped"], json!([
            {"path":"source:3/twin.txt","reason":"Unknown workspace source folder 3."},
            {"path":"source:012/twin.txt","reason":"Unknown workspace source folder 12."}
        ]));
    }
    let issue = json!({"workspace":"fixture","paths":["source:2/guide.txt"],"asResource":true});
    let issued = opened
        .call_read(issue.as_object().unwrap(), OWNER, &scope, false)
        .unwrap();
    assert_eq!(
        issued["structuredContent"]["items"][0]["mimeType"],
        "text/plain"
    );
    let uri = issued["structuredContent"]["resourceLink"]["uri"]
        .as_str()
        .unwrap();
    let mut request = frame(95, json!({}));
    request["method"] = json!("resources/read");
    request["params"]
        .as_object_mut()
        .unwrap()
        .retain(|key, _| key == "_meta");
    request["params"]["uri"] = json!(uri);
    let mut artifact_wire = ReadConnection::new(None);
    let mut local = LiveRead {
        profile: &open_profile,
        direct_private_paths: None,
        work_db: None,
        principal_fingerprint: OWNER,
        repository_read_aliases: &scope,
        connector: false,
    };
    let artifact = artifact_wire
        .dispatch_live_read(&request, &config, &mut local, |_| {
            panic!("canonical resource redemption cannot fall back")
        })
        .unwrap();
    assert_eq!(artifact["result"]["cacheScope"], "private");
    assert_eq!(
        artifact["result"]["contents"][0]["blob"],
        "aW5kZXBlbmRlbnRseSBjb25maWd1cmVkIHNlY29uZGFyeSBmaWxl"
    );
    assert_eq!(
        opened.read_resource(uri, PEER, &scope).unwrap_err(),
        "Rel.AI artifact resource is unavailable."
    );
    assert_eq!(
        opened
            .read_resource(uri, OWNER, &std::collections::BTreeSet::new())
            .unwrap_err(),
        "Rel.AI artifact resource is unavailable."
    );
    fs::write(
        secondary.join("guide.txt"),
        "independently configured secondary fill",
    )
    .unwrap();
    assert_eq!(
        opened.read_resource(uri, OWNER, &scope).unwrap_err(),
        "Artifact no longer matches its issued claim."
    );
    let independent =
        json!({"workspace":"fixture","independent":true,"outputRef":OUTPUT,"byteOffset":0});
    let independent_read = get(&mut db, OWNER, 9, independent.clone());
    assert_eq!(
        independent_read["result"]["structuredContent"]["items"][0]["content"],
        "independent output\n"
    );
    let denied_independent = get(&mut db, PEER, 10, independent);
    assert_eq!(
        denied_independent["error"]["message"],
        "Retained output unavailable."
    );
    let bad = get(
        &mut db,
        OWNER,
        11,
        json!({
            "workspace":"fixture","work_id":WORK,"independent":true,"paths":["note.txt"]
        }),
    );
    assert_eq!(bad["error"]["message"], "TASK_SCOPE_CONFLICT");
    let pending = format!("{PENDING_PREFIX}{WORK}");
    let ready = || match opened
        .prepare_read(files.as_object().unwrap(), OWNER, &scope, false)
        .unwrap()
    {
        ReadPreparation::Ready(effect) => effect,
        _ => panic!("bound normal Read would not mutate Work"),
    };
    let late = ready();
    let waiting = ready();
    assert_eq!(late.workspace(), "fixture");
    assert_eq!(late.work_id(), Some(WORK));
    assert_eq!(late.clear_revision(), Some(0));
    assert!(!late.is_terminal_reference());
    let writer = Connection::open(&state_file).unwrap();
    assert_eq!(
        opened
            .execute_prepared_read(late, &scope, &mut || {
                writer
                    .execute(
                        "INSERT INTO state_meta VALUES(?1,'fixture-transition')",
                        [&pending],
                    )
                    .unwrap();
                Ok(())
            })
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE",
        "a Work transition at the Go/effect boundary must discard any bytes",
    );
    assert_eq!(
        opened
            .execute_prepared_read(waiting, &scope, &mut || panic!(
                "revoked scope must not enter effect"
            ))
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE",
    );
    assert_eq!(
        opened
            .call_read(files.as_object().unwrap(), OWNER, &scope, false)
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE"
    );
    let during = get(&mut db, OWNER, 7, files.clone());
    assert_eq!(during["error"]["message"], "TASK_HISTORY_UNAVAILABLE");
    // The actual writer must clear only its own token in the exact accepted
    // publication transaction; this fixture keeps the fence until the new
    // settled terminal row is visible.
    publish(&mut db, 2, "completed");
    writer
        .execute(
            "DELETE FROM state_meta WHERE key=?1 AND value='fixture-transition'",
            [&pending],
        )
        .unwrap();
    drop(writer);
    drop(db);
    let mut db = Connection::open(&state_file).unwrap();
    let after = get(&mut db, OWNER, 3, files);
    assert_eq!(after["error"]["message"], "INVALID_TASK_STATE");
    let log_args = json!({"work_id":WORK,"outputRef":OUTPUT,"byteOffset":0});
    let terminal = opened
        .prepare_read(log_args.as_object().unwrap(), OWNER, &scope, false)
        .unwrap();
    let ReadPreparation::Ready(terminal) = terminal else {
        panic!("a retained terminal result is read-only")
    };
    assert_eq!(terminal.work_id(), Some(WORK));
    assert!(terminal.is_terminal_reference());
    assert_eq!(terminal.clear_revision(), Some(0));
    assert_eq!(
        opened
            .execute_prepared_read(terminal, &scope, &mut || Ok(()))
            .unwrap()["structuredContent"]["items"][0]["base64"],
        "Yf8K"
    );
    let resumed = get(&mut db, OWNER, 4, log_args.clone());
    let body = &resumed["result"]["structuredContent"];
    assert_eq!(body["workspace"], "fixture");
    assert_eq!(body["items"][0]["base64"], "Yf8K");
    assert_eq!(body["items"][0]["nextOffset"], 3);
    assert!(body["principalFingerprint"].is_null());

    // The old descriptor helper's 4 MiB input / 1 MiB output limits
    // must not apply to the canonical action. The largest stock spill is
    // sparse after the requested line, so this proof stays small on disk.
    {
        use std::io::Write;
        let reference = "spill_stocklinebudget0123456789";
        put_spill(&profile, WORK, reference, b"");
        let namespace = format!("{:x}", Sha256::digest(WORK.as_bytes()));
        let path = profile
            .join("output-spills")
            .join(&namespace[..32])
            .join(format!("{reference}.log"));
        let budget = 10 * 1024 * 1024;
        let mut line = vec![b'x'; budget + 39];
        line[0] = 0; // Retained process logs are not ordinary-file binary sniffed.
        line[65_534..65_538].copy_from_slice("🐝".as_bytes());
        let line_bytes = line.len();
        line[line_bytes - 2..].copy_from_slice(b"\r\n");
        let cap = 32 * 1024 * 1024;
        let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.write_all(&line).unwrap();
        drop(line);
        file.set_len(cap).unwrap();

        let large = json!({"work_id":WORK,"outputRef":reference,"maxBytes":budget,
            "startLine":1,"endLine":1});
        let ready = opened
            .prepare_read(large.as_object().unwrap(), OWNER, &scope, false)
            .unwrap();
        let ReadPreparation::Ready(effect) = ready else {
            panic!("a large retained read is not a Work mutation");
        };
        assert!(effect.is_terminal_reference());
        let result = opened
            .execute_prepared_read(effect, &scope, &mut || Ok(()))
            .unwrap();
        let item = &result["structuredContent"]["items"][0];
        assert_eq!(item["bytes"], cap);
        assert_eq!(item["returnedBytes"], budget);
        assert_eq!(
            format!(
                "{:x}",
                Sha256::digest(item["content"].as_str().unwrap().as_bytes())
            ),
            "058d9880b4eb84b8a78326ed9abf30630727042ada0c3165ad7c7174caa2a82f"
        );
        assert_eq!(item["lineCount"], 2);
        assert_eq!(
            item["lineRange"],
            json!({"startLine":1,"endLine":1,"totalLines":2})
        );
        assert_eq!(item["truncated"], true);
        assert!(
            item["hint"]
                .as_str()
                .unwrap()
                .contains("(spill has 2 lines)")
        );

        file.set_len(cap + 1).unwrap();
        assert_eq!(
            opened
                .call_read(large.as_object().unwrap(), OWNER, &scope, false)
                .unwrap_err(),
            "Retained output unavailable."
        );
    }

    let peer = get(&mut db, PEER, 5, log_args.clone());
    assert_eq!(peer["error"]["message"], "TASK_NOT_FOUND");
    // An older writer physically touches the row without participating in
    // the settlement protocol. Its invalidated state cannot disclose bytes.
    Connection::open(&state_file)
        .unwrap()
        .execute(
            "UPDATE task_history SET payload=payload WHERE id=?1",
            [WORK],
        )
        .unwrap();
    let stale = get(&mut db, OWNER, 6, log_args.clone());
    assert_eq!(stale["error"]["message"], "TASK_HISTORY_UNAVAILABLE");
    let before_plan = json!({"revision":1,"steps":[{
        "id":"read-note","title":"Read the selected note","status":"pending"
    }]});
    let before_hash = publish_scope(&mut db, 3, "running", "", Some(before_plan.clone()));
    let change = json!({"work_id":WORK,"workspace":"fixture","paths":["note.txt"],
        "guidanceMode":"none","taskProgress":{"id":"read-note","status":"completed","detail":"done"}});
    let requested = change.as_object().unwrap();
    let prepare = || match opened.begin_read(requested, OWNER, &scope, false).unwrap() {
        ReadStart::NeedsSettlement(pending) => pending,
        ReadStart::Complete(_) => panic!("cannot read before the matched Work effect"),
    };
    let pending = prepare();
    assert_eq!(
        pending.work_intent(),
        &json!({
            "workId":WORK,"principalFingerprint":OWNER,"updatedAtMs":3,"clearRevision":0,
            "payloadSha256":before_hash,"previousWorkspace":null,"targetAlias":"fixture",
            "taskProgress":{"id":"read-note","status":"completed","detail":"done"}
        })
    );
    let ack = |stamp, digest: &str, rev| -> WorkSettlementAck {
        serde_json::from_value(json!({"updatedAtMs":stamp,"payloadSha256":digest,
            "clearRevision":0,"planRevision":rev}))
        .unwrap()
    };
    assert_eq!(
        opened
            .finish_read(pending, ack(3, &before_hash, 1), &scope)
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE"
    );
    let mut invalid = requested.clone();
    invalid.insert("paths".into(), json!("not a list"));
    assert!(opened.begin_read(&invalid, OWNER, &scope, false).is_err());
    assert!(opened.begin_read(requested, PEER, &scope, false).is_err());
    let pending = prepare();
    let next_plan = json!({"revision":2,"steps":[{
        "id":"read-note","title":"Read the selected note","status":"completed","detail":"done"
    }]});
    let committed_hash = publish_scope(&mut db, 4, "running", "fixture", Some(next_plan.clone()));
    let ready_settled = opened
        .prepare_settled_read(pending, ack(4, &committed_hash, 2), &scope)
        .unwrap();
    assert_eq!(ready_settled.workspace(), "fixture");
    assert_eq!(ready_settled.work_id(), Some(WORK));
    assert_eq!(ready_settled.clear_revision(), Some(0));
    let after_settlement = opened
        .execute_prepared_read(ready_settled, &scope, &mut || Ok(()))
        .unwrap();
    assert_eq!(
        after_settlement["structuredContent"]["items"][0]["content"],
        "inert exact file\n"
    );
    assert!(after_settlement["structuredContent"]["principalFingerprint"].is_null());

    // Semantically unchanged progress is accepted without rewriting the row.
    let no_change = prepare();
    assert_eq!(no_change.work_intent()["previousWorkspace"], "fixture");
    assert!(
        opened
            .finish_read(no_change, ack(4, &committed_hash, 2), &scope)
            .is_ok()
    );
    let revoked = prepare();
    assert_eq!(
        opened
            .finish_read(
                revoked,
                ack(4, &committed_hash, 2),
                &std::collections::BTreeSet::new()
            )
            .unwrap_err(),
        "AUTHORIZATION_DENIED"
    );

    // Even a real later owner write must not satisfy an earlier prepared Read.
    let mut altered = change.clone();
    altered["taskProgress"]["status"] = json!("blocked");
    let stale = match opened
        .begin_read(altered.as_object().unwrap(), OWNER, &scope, false)
        .unwrap()
    {
        ReadStart::NeedsSettlement(pending) => pending,
        _ => panic!("expected another exact Work effect"),
    };
    let mut intervened = next_plan;
    intervened["revision"] = json!(3);
    intervened["steps"][0]["status"] = json!("skipped");
    let other_hash = publish_scope(&mut db, 5, "running", "fixture", Some(intervened));
    assert_eq!(
        opened
            .finish_read(stale, ack(5, &other_hash, 3), &scope)
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE"
    );
    // Direct reads/progress under projectless Work must never persist the
    // display alias as workspace. Keep the existing exact owner/plan fence.
    let prior = publish_scope(&mut db, 6, "running", "", Some(before_plan));
    assert_eq!(
        outside_read(&direct_work).unwrap()["structuredContent"]["workspace"],
        "@filesystem"
    );
    direct_work["taskProgress"] = json!({"id":"read-note","status":"completed","detail":"done"});
    let before = || match direct_owner
        .begin_read(direct_work.as_object().unwrap(), OWNER, &scope, false)
        .unwrap()
    {
        ReadStart::NeedsSettlement(pending) => pending,
        _ => panic!("cannot read direct file before plan-only update"),
    };
    let planned = before();
    assert_eq!(planned.work_intent()["targetAlias"], "");
    assert!(planned.work_intent()["previousWorkspace"].is_null());
    assert_eq!(planned.work_intent()["payloadSha256"], prior);
    let next = json!({"revision":2,"steps":[{
        "id":"read-note","title":"Read the selected note","status":"completed","detail":"done"
    }]});
    let hash = publish_scope(&mut db, 7, "running", "", Some(next.clone()));
    let result = direct_owner
        .finish_read(planned, ack(7, &hash, 2), &scope)
        .unwrap();
    assert_eq!(
        result["structuredContent"]["items"][0]["content"],
        "sample first\nsample second\n"
    );
    assert!(result["structuredContent"]["payloadSha256"].is_null());
    let durable_alias: String = db
        .query_row(
            "SELECT workspace FROM task_history_summaries WHERE id=?1",
            [WORK],
            |row| row.get(0),
        )
        .unwrap();
    assert!(durable_alias.is_empty());
    let planned = before();
    let moved = outside.with_file_name("old-outside");
    fs::rename(&outside, &moved).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sample.txt"), "replacement must not be read").unwrap();
    assert_eq!(
        direct_owner
            .finish_read(planned, ack(7, &hash, 2), &scope)
            .unwrap_err(),
        "DIRECT_FILESYSTEM_ROOT_UNAVAILABLE",
    );
    // The exact stock public Read supports a named skill during first Work
    // bind or inline progress. Neither the skill validator nor file effect
    // should see the separately settled raw Work metadata as skill fields.
    let mut skill_plan = json!({"revision":1,"steps":[{
        "id":"inspect-skill","title":"Read inert skill data","status":"pending"
    }]});
    let hash = publish_scope(&mut db, 8, "running", "", Some(skill_plan.clone()));
    let named = json!({"work_id":WORK,"workspace":"fixture","skill":"v2-project"});
    let named_preflight = |args: &Value| {
        let ReadPreparation::NeedsSettlement(pending) = opened
            .prepare_read(args.as_object().unwrap(), OWNER, &scope, false)
            .unwrap()
        else {
            panic!("named Read must wait for the same Work owner settlement");
        };
        pending
    };
    let binding = named_preflight(&named);
    assert_eq!(binding.work_intent()["targetAlias"], "fixture");
    assert!(binding.work_intent()["previousWorkspace"].is_null());
    assert_eq!(binding.work_intent()["payloadSha256"], hash);
    assert!(binding.work_intent().get("taskProgress").is_none());

    let mut named_first = named;
    named_first["taskProgress"] = json!({"id":"inspect-skill","status":"in_progress"});
    assert!(opened.prepare_read(named_first.as_object().unwrap(), PEER, &scope, false).is_err());
    let mut ambiguous = named_first.clone();
    ambiguous["paths"] = json!(["note.txt"]);
    assert!(opened.prepare_read(ambiguous.as_object().unwrap(), OWNER, &scope, false).is_err());
    let pending = named_preflight(&named_first);
    assert_eq!(pending.work_intent()["taskProgress"], named_first["taskProgress"]);
    assert!(pending.work_intent()["previousWorkspace"].is_null());
    skill_plan["revision"] = json!(2);
    skill_plan["steps"][0]["status"] = json!("in_progress");
    let hash = publish_scope(&mut db, 9, "running", "fixture", Some(skill_plan.clone()));
    let ready = opened.prepare_settled_read(pending, ack(9, &hash, 2), &scope).unwrap();
    assert_eq!((ready.workspace(), ready.work_id()), ("fixture", Some(WORK)));
    let result = opened.execute_prepared_read(ready, &scope, &mut || Ok(())).unwrap();
    assert_eq!(result["structuredContent"]["items"][0]["type"], "skill");
    assert_eq!(result["structuredContent"]["items"][0]["name"], "v2-project");
    assert_eq!(result["structuredContent"]["items"][0]["source"], "project");

    // A second named Read infers only the currently bound workspace and
    // advances the same owner plan without requiring a redundant selector.
    let named_inferred = json!({"work_id":WORK,"skill":"v2-project",
        "taskProgress":{"id":"inspect-skill","status":"completed"}});
    let pending = named_preflight(&named_inferred);
    assert_eq!(pending.work_intent()["previousWorkspace"], "fixture");
    assert_eq!(pending.work_intent()["targetAlias"], "fixture");
    skill_plan["revision"] = json!(3);
    skill_plan["steps"][0]["status"] = json!("completed");
    let hash = publish_scope(&mut db, 10, "running", "fixture", Some(skill_plan));
    let result = opened.finish_read(pending, ack(10, &hash, 3), &scope).unwrap();
    assert_eq!(result["structuredContent"]["workspace"], "fixture");
    assert_eq!(result["structuredContent"]["items"][0]["path"], ".agents/skills/v2-project/SKILL.md");
    drop(db);
    let wal = profile.join("durable-state.sqlite-wal");
    let shm = profile.join("durable-state.sqlite-shm");
    assert!(!wal.exists() && !shm.exists());
    assert_eq!(
        opened
            .call_read(log_args.as_object().unwrap(), OWNER, &scope, false)
            .unwrap_err(),
        "TASK_HISTORY_UNAVAILABLE"
    );
    assert!(
        !wal.exists() && !shm.exists(),
        "Read must not cold-open a closed Work journal"
    );
    let mut changed = config.clone();
    changed["workspaces"]["fixture"]["path"] = json!(other);
    fs::write(&config_path, changed.to_string()).unwrap();
    assert_eq!(
        opened
            .call_read(
                ordinary_before_history.as_object().unwrap(),
                OWNER,
                &scope,
                false
            )
            .unwrap_err(),
        "Configured Read profile unavailable."
    );
}
